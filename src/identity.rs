//! Monograma e cor de um projeto, com a mesma regra do t7code (`apps/web/src/projectIdentity.ts`).

/// Cores tom 400 do Tailwind, na mesma ordem de `PROJECT_ICON_COLORS` do t7code.
pub const PROJECT_COLORS: [[u8; 3]; 18] = [
    [0x9c, 0xa3, 0xaf], // gray
    [0xf8, 0x71, 0x71], // red
    [0xfb, 0x92, 0x3c], // orange
    [0xfb, 0xbf, 0x24], // amber
    [0xfa, 0xcc, 0x15], // yellow
    [0xa3, 0xe6, 0x35], // lime
    [0x4a, 0xde, 0x80], // green
    [0x34, 0xd3, 0x99], // emerald
    [0x2d, 0xd4, 0xbf], // teal
    [0x22, 0xd3, 0xee], // cyan
    [0x38, 0xbd, 0xf8], // sky
    [0x60, 0xa5, 0xfa], // blue
    [0x81, 0x8c, 0xf8], // indigo
    [0xa7, 0x8b, 0xfa], // violet
    [0xc0, 0x84, 0xfc], // purple
    [0xe8, 0x79, 0xf9], // fuchsia
    [0xf4, 0x72, 0xb6], // pink
    [0xfb, 0x71, 0x85], // rose
];

/// Duas letras: a primeira da primeira palavra, mais o primeiro dígito dessa palavra; sem
/// dígito, a primeira letra da última palavra; com uma palavra só, a última letra dela.
pub fn monogram(name: &str) -> String {
    let words: Vec<&str> = name
        .trim()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let Some(first_word) = words.first() else {
        return "PR".into();
    };
    let glyphs: Vec<char> = first_word.chars().collect();
    let first = glyphs[0];
    let second = glyphs[1..]
        .iter()
        .copied()
        .find(|c| c.is_numeric())
        .or_else(|| {
            if words.len() > 1 {
                words.last().and_then(|w| w.chars().next())
            } else {
                glyphs.last().copied()
            }
        })
        .unwrap_or(first);
    format!("{first}{second}")
        .to_uppercase()
        .chars()
        .take(2)
        .collect()
}

/// Índice em [`PROJECT_COLORS`] por hash do nome.
pub fn color_index(name: &str) -> usize {
    let seed = name.trim().to_lowercase();
    let seed = if seed.is_empty() {
        "project".to_string()
    } else {
        seed
    };
    // O t7code itera por code point (`for of` em JS) e usa `codePointAt`.
    seed.chars().fold(0usize, |idx, c| {
        (idx * 31 + c as usize) % PROJECT_COLORS.len()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monogramas_dos_prints() {
        assert_eq!(monogram("teste-Protheus"), "TP");
        assert_eq!(monogram("totvs"), "TS");
    }

    #[test]
    fn monograma_com_digito_e_casos_limite() {
        assert_eq!(monogram("t7code"), "T7");
        assert_eq!(monogram("rio-dominion"), "RD");
        assert_eq!(monogram("x"), "XX");
        assert_eq!(monogram("  "), "PR");
    }

    #[test]
    fn cor_e_estavel_e_dentro_da_paleta() {
        assert_eq!(color_index("Prumo"), color_index("prumo"));
        assert!(color_index("qualquer coisa") < PROJECT_COLORS.len());
    }
}
