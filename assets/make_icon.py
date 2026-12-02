"""Gera o ícone do Prumo (um prumo de pedreiro: fio + peso) em assets/icon.ico e assets/icon.png.

Uso: python assets/make_icon.py   (requer Pillow)
"""

from pathlib import Path

from PIL import Image, ImageDraw

S = 1024  # desenha grande e reduz, para bordas suaves
OUT = Path(__file__).resolve().parent

BG = (31, 31, 35, 255)
FIO = (212, 212, 216, 255)
TAMPA = (217, 119, 6, 255)
CLARO = (252, 211, 77, 255)
ESCURO = (245, 158, 11, 255)


def draw() -> Image.Image:
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    d.rounded_rectangle([0, 0, S - 1, S - 1], radius=int(S * 0.22), fill=BG)

    cx = S // 2
    # Fio
    d.rounded_rectangle([cx - 14, 120, cx + 14, 430], radius=14, fill=FIO)
    # Tampa do peso
    d.rounded_rectangle([cx - 95, 400, cx + 95, 480], radius=24, fill=TAMPA)
    # Corpo: ombros arredondados que afunilam até a ponta
    top, shoulder, tip = 470, 620, 905
    w = 215
    left = [(cx - 95, top), (cx - w, shoulder - 70), (cx - w, shoulder), (cx, tip)]
    right = [(cx + 95, top), (cx + w, shoulder - 70), (cx + w, shoulder), (cx, tip)]
    d.polygon([(cx, top)] + left[0:] + [(cx, tip)], fill=CLARO)
    d.polygon([(cx, top)] + right[0:] + [(cx, tip)], fill=ESCURO)
    return img


def main() -> None:
    big = draw()
    big.resize((256, 256), Image.LANCZOS).save(OUT / "icon.png")
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    big.save(OUT / "icon.ico", sizes=[(s, s) for s in sizes])
    print("ok:", OUT / "icon.ico", OUT / "icon.png")


if __name__ == "__main__":
    main()
