//! Imagens anexadas ao chat: preparo (decodifica, reduz, recodifica) e conversão para base64.
//!
//! Tudo aqui é pesado (decodificar um PNG de 4K leva dezenas de ms) e roda fora da thread da
//! UI: no preparo do compositor, na leitura do JSONL e no leitor do `agy acp`. A UI só recebe a
//! miniatura pronta e sobe a textura.

use std::fmt;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine;
use eframe::egui::ColorImage;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, imageops::FilterType};

/// Lado maior máximo: o tamanho que o Claude usa sem reamostrar.
pub const MAX_SIDE: u32 = 1568;
/// Acima disso o PNG vira JPEG (≈ 4,7 MB em base64, abaixo do limite de 5 MB da API).
pub const MAX_BYTES: usize = 3_500_000;
pub const MAX_PER_MESSAGE: usize = 10;
/// Lado maior da miniatura decodificada (2x a maior exibição, para telas com escala 200%).
pub const THUMB_SIDE: u32 = 192;
/// Lado maior da imagem aberta no visualizador.
pub const VIEW_SIDE: u32 = 2048;
const JPEG_QUALITY: u8 = 85;
/// Extensões aceitas ao soltar ou escolher arquivos.
pub const EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];

/// Imagem pronta para envio: bytes já no formato final, sem base64 (gerado na hora de enviar).
#[derive(Clone)]
pub struct Attachment {
    pub mime: &'static str,
    pub data: Arc<[u8]>,
    /// Dimensões lidas do cabeçalho; 0 quando desconhecidas.
    pub width: u32,
    pub height: u32,
    /// Hash do conteúdo: chave do cache de miniaturas.
    pub key: u64,
}

impl fmt::Debug for Attachment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Attachment({}, {}x{}, {} bytes)",
            self.mime,
            self.width,
            self.height,
            self.data.len()
        )
    }
}

impl PartialEq for Attachment {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key && self.data.len() == other.data.len()
    }
}

impl Attachment {
    fn new(mime: &'static str, data: Vec<u8>, width: u32, height: u32) -> Self {
        let mut h = DefaultHasher::new();
        data.hash(&mut h);
        Self {
            mime,
            key: h.finish(),
            data: data.into(),
            width,
            height,
        }
    }

    /// Bloco de imagem vindo do JSONL ou do ACP. Lê só o cabeçalho para as dimensões.
    pub fn from_base64(mime: &str, data: &str) -> Option<Self> {
        let mime = static_mime(mime)?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data.trim())
            .ok()?;
        let (width, height) = ImageReader::new(Cursor::new(&bytes))
            .with_guessed_format()
            .ok()
            .and_then(|r| r.into_dimensions().ok())
            .unwrap_or((0, 0));
        Some(Self::new(mime, bytes, width, height))
    }

    /// Imagem PNG ou JPEG lida do disco (histórico), sem recodificar.
    pub fn from_bytes(bytes: Vec<u8>) -> Option<Self> {
        let reader = ImageReader::new(Cursor::new(&bytes))
            .with_guessed_format()
            .ok()?;
        let mime = match reader.format()? {
            ImageFormat::Png => "image/png",
            ImageFormat::Jpeg => "image/jpeg",
            _ => return None,
        };
        let (width, height) = reader.into_dimensions().ok().unwrap_or((0, 0));
        Some(Self::new(mime, bytes, width, height))
    }

    pub fn base64(&self) -> String {
        base64::engine::general_purpose::STANDARD.encode(&self.data)
    }

    /// Imagem decodificada com o lado maior limitado a `max_side`.
    pub fn decode(&self, max_side: u32) -> Result<ColorImage, String> {
        let img = decode_oriented(&self.data)?;
        Ok(to_color_image(&fit(img, max_side)))
    }
}

/// Resultado do preparo: anexo final mais a miniatura já decodificada.
pub struct Prepared {
    pub attachment: Attachment,
    pub thumb: ColorImage,
}

/// Imagem colada (Ctrl+V).
pub fn prepare_color_image(image: &ColorImage) -> Result<Prepared, String> {
    let [w, h] = image.resolution();
    let rgba: Vec<u8> = image
        .pixels()
        .iter()
        .flat_map(|c| c.to_srgba_unmultiplied())
        .collect();
    let buf = image::RgbaImage::from_raw(w as u32, h as u32, rgba)
        .ok_or_else(|| "Imagem colada inválida".to_string())?;
    finish(DynamicImage::ImageRgba8(buf), None)
}

/// Arquivo solto ou escolhido no seletor.
pub fn prepare_file(path: &Path) -> Result<Prepared, String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let bytes = std::fs::read(path).map_err(|e| format!("Não foi possível ler {name}: {e}"))?;
    prepare_bytes(&bytes).map_err(|e| format!("{name}: {e}"))
}

/// Bytes de um arquivo de imagem. PNG e JPEG dentro dos limites seguem como estão (sem perder
/// qualidade nem crescer); o resto é reduzido e recodificado.
pub fn prepare_bytes(bytes: &[u8]) -> Result<Prepared, String> {
    let format = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.format());
    let keep = match format {
        Some(ImageFormat::Png) => Some("image/png"),
        Some(ImageFormat::Jpeg) => Some("image/jpeg"),
        Some(ImageFormat::Gif | ImageFormat::WebP) => None,
        _ => return Err("formato não suportado (use PNG, JPEG, GIF ou WebP)".into()),
    };
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .into_decoder()
        .map_err(|e| format!("imagem inválida ({e})"))?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img =
        DynamicImage::from_decoder(decoder).map_err(|e| format!("imagem inválida ({e})"))?;
    let rotated = orientation != image::metadata::Orientation::NoTransforms;
    img.apply_orientation(orientation);
    let fits = img.width() <= MAX_SIDE && img.height() <= MAX_SIDE && bytes.len() <= MAX_BYTES;
    let original = match keep {
        Some(mime) if fits && !rotated => Some((mime, bytes)),
        _ => None,
    };
    finish(img, original)
}

/// Reduz, recodifica (ou reaproveita o original) e gera a miniatura.
fn finish(img: DynamicImage, original: Option<(&'static str, &[u8])>) -> Result<Prepared, String> {
    let img = fit(img, MAX_SIDE);
    let thumb = to_color_image(&fit(img.clone(), THUMB_SIDE));
    let (w, h) = (img.width(), img.height());
    let attachment = match original {
        Some((mime, bytes)) => Attachment::new(mime, bytes.to_vec(), w, h),
        None => {
            let png = encode_png(&img)?;
            if png.len() <= MAX_BYTES {
                Attachment::new("image/png", png, w, h)
            } else {
                let (jpeg, w, h) = encode_jpeg_within(img)?;
                Attachment::new("image/jpeg", jpeg, w, h)
            }
        }
    };
    Ok(Prepared { attachment, thumb })
}

/// JPEG abaixo de `MAX_BYTES`: tenta qualidade 85, depois menos, depois reduz a imagem. Foto
/// comum cabe na primeira tentativa; o resto garante o limite da API (ruído, texturas finas).
fn encode_jpeg_within(mut img: DynamicImage) -> Result<(Vec<u8>, u32, u32), String> {
    loop {
        for quality in [JPEG_QUALITY, 70, 55] {
            let jpeg = encode_jpeg(&img, quality)?;
            if jpeg.len() <= MAX_BYTES {
                return Ok((jpeg, img.width(), img.height()));
            }
        }
        let side = img.width().max(img.height()) * 3 / 4;
        if side < 64 {
            return Err("imagem grande demais".into());
        }
        img = img.resize(side, side, FilterType::Triangle);
    }
}

fn fit(img: DynamicImage, max_side: u32) -> DynamicImage {
    if img.width() <= max_side && img.height() <= max_side {
        img
    } else {
        img.resize(max_side, max_side, FilterType::CatmullRom)
    }
}

fn encode_png(img: &DynamicImage) -> Result<Vec<u8>, String> {
    let mut out = Cursor::new(Vec::new());
    let result = if img.color().has_alpha() {
        DynamicImage::ImageRgba8(img.to_rgba8()).write_to(&mut out, ImageFormat::Png)
    } else {
        DynamicImage::ImageRgb8(img.to_rgb8()).write_to(&mut out, ImageFormat::Png)
    };
    result.map_err(|e| format!("falha ao gerar PNG ({e})"))?;
    Ok(out.into_inner())
}

fn encode_jpeg(img: &DynamicImage, quality: u8) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality)
        .encode_image(&DynamicImage::ImageRgb8(img.to_rgb8()))
        .map_err(|e| format!("falha ao gerar JPEG ({e})"))?;
    Ok(out)
}

fn decode_oriented(bytes: &[u8]) -> Result<DynamicImage, String> {
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .into_decoder()
        .map_err(|e| e.to_string())?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    img.apply_orientation(orientation);
    Ok(img)
}

fn to_color_image(img: &DynamicImage) -> ColorImage {
    let rgba = img.to_rgba8();
    ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], &rgba)
}

fn static_mime(mime: &str) -> Option<&'static str> {
    match mime.trim().to_ascii_lowercase().as_str() {
        "image/png" => Some("image/png"),
        "image/jpeg" | "image/jpg" => Some("image/jpeg"),
        "image/gif" => Some("image/gif"),
        "image/webp" => Some("image/webp"),
        _ => None,
    }
}

/// O arquivo tem uma das extensões aceitas (checagem barata antes de ler o conteúdo).
pub fn has_image_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Anexo do compositor: imagem (em preparo numa thread ou pronta) ou arquivo qualquer, que
/// segue por caminho.
pub struct PendingAttachment {
    /// Identificador local, para casar o resultado da thread de preparo.
    pub id: u64,
    pub ready: Option<Attachment>,
    /// Arquivo que não é imagem: vai como caminho no texto da mensagem, sem preparo.
    pub file: Option<PathBuf>,
}

impl PendingAttachment {
    /// Imagem ainda sendo decodificada (arquivos nunca ficam "em preparo").
    pub fn is_preparing(&self) -> bool {
        self.ready.is_none() && self.file.is_none()
    }
}

/// Acrescenta ao texto a lista de arquivos anexados. O agente os lê pelos caminhos com as
/// próprias ferramentas (o PDF, por exemplo, o `Read` do Claude abre direto).
pub fn with_files(text: String, files: &[PathBuf]) -> String {
    if files.is_empty() {
        return text;
    }
    let list: Vec<String> = files.iter().map(|p| format!("- {}", p.display())).collect();
    let block = format!(
        "Arquivos anexados (leia pelos caminhos):\n{}",
        list.join("\n")
    );
    if text.trim().is_empty() {
        block
    } else {
        format!("{}\n\n{block}", text.trim_end())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arquivos_entram_como_lista_de_caminhos_no_fim() {
        let files = [PathBuf::from("C:/docs/a.pdf"), PathBuf::from("b.csv")];
        let out = with_files("resuma".into(), &files);
        assert_eq!(
            out,
            "resuma\n\nArquivos anexados (leia pelos caminhos):\n- C:/docs/a.pdf\n- b.csv"
        );
        assert!(with_files(String::new(), &files).starts_with("Arquivos anexados"));
        assert_eq!(with_files("oi".into(), &[]), "oi");
        let preparando = PendingAttachment {
            id: 1,
            ready: None,
            file: None,
        };
        let arquivo = PendingAttachment {
            id: 2,
            ready: None,
            file: Some("x".into()),
        };
        assert!(preparando.is_preparing() && !arquivo.is_preparing());
    }
    use image::{Rgb, RgbImage, Rgba, RgbaImage};

    fn png_bytes(img: DynamicImage) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn png_pequeno_segue_como_esta() {
        let bytes = png_bytes(DynamicImage::ImageRgb8(RgbImage::from_pixel(
            40,
            20,
            Rgb([255, 0, 0]),
        )));
        let p = prepare_bytes(&bytes).unwrap();
        assert_eq!(p.attachment.mime, "image/png");
        assert_eq!(&*p.attachment.data, bytes.as_slice());
        assert_eq!((p.attachment.width, p.attachment.height), (40, 20));
        assert_eq!(p.thumb.resolution(), [40, 20]);
    }

    #[test]
    fn imagem_grande_e_reduzida_para_o_lado_maximo() {
        let bytes = png_bytes(DynamicImage::ImageRgb8(RgbImage::from_pixel(
            3136,
            1000,
            Rgb([10, 20, 30]),
        )));
        let p = prepare_bytes(&bytes).unwrap();
        assert_eq!(p.attachment.width, MAX_SIDE);
        assert_eq!(p.attachment.height, 500);
        assert_eq!(p.thumb.resolution()[0], THUMB_SIDE as usize);
        let back = image::load_from_memory(&p.attachment.data).unwrap();
        assert_eq!((back.width(), back.height()), (MAX_SIDE, 500));
    }

    #[test]
    fn png_pesado_vira_jpeg() {
        // Ruído não comprime: o PNG de 1568x1568 passa de 3,5 MB.
        let mut seed = 0x1234_5678u32;
        let img = RgbImage::from_fn(MAX_SIDE, MAX_SIDE, |_, _| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let [a, b, c, _] = seed.to_le_bytes();
            Rgb([a, b, c])
        });
        let p = finish(DynamicImage::ImageRgb8(img), None).unwrap();
        assert_eq!(p.attachment.mime, "image/jpeg");
        assert!(p.attachment.data.len() <= MAX_BYTES);
    }

    #[test]
    fn gif_vira_png_e_formato_estranho_e_recusado() {
        let mut gif = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(RgbaImage::from_pixel(8, 8, Rgba([0, 255, 0, 255])))
            .write_to(&mut gif, ImageFormat::Gif)
            .unwrap();
        let p = prepare_bytes(gif.get_ref()).unwrap();
        assert_eq!(p.attachment.mime, "image/png");
        assert!(p.attachment.data.starts_with(b"\x89PNG"));

        assert!(prepare_bytes(b"isto nao e imagem").is_err());
        assert!(has_image_extension(Path::new("a/B.JPG")));
        assert!(!has_image_extension(Path::new("a/b.pdf")));
    }

    #[test]
    fn colada_vira_png_e_ida_e_volta_em_base64() {
        let img = ColorImage::new([4, 3], vec![eframe::egui::Color32::BLUE; 12]);
        let p = prepare_color_image(&img).unwrap();
        assert_eq!(p.attachment.mime, "image/png");
        let again = Attachment::from_base64("image/png", &p.attachment.base64()).unwrap();
        assert_eq!(again, p.attachment);
        assert_eq!((again.width, again.height), (4, 3));
        assert!(Attachment::from_base64("application/pdf", "AAAA").is_none());
    }
}
