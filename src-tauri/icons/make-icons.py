"""Icon-Generator fuer VT3 Gen2 Hub.

Erzeugt aus EINER 512px-Master-Zeichnung alle Icon-Dateien:
  - tray.png   32x32    Tray-Icon (Taskleisten-Benachrichtigungsarea)
  - icon.png   512x512  App-Icon (Bundle-Referenz, Fenster)
  - icon.ico   Multi-Size (16/24/32/48/64/128/256) fuer die EXE —
                        daraus entsteht das Taskleisten-/Fenster-Icon.

Design (gleich wie das App-Dark-Theme): dunkles Tile #0b0e14 mit
Radius 22% und dezentem Cyan-Rand, Cyan-Gradient-Maus (vertikaler
Verlauf wie die App-Buttons), Aussparungen (Scrollwheel-Schlitz +
Button-Trennung bis zur Vorderkante) per ImageChops.multiply an die
Korperform geclippt. Kein Glow (verwascht bei kleinen Groessen).

Ausfuehren:  python make-icons.py   (PIL noetig)
"""
import os

from PIL import Image, ImageChops, ImageDraw

S = 512
BG = (11, 14, 20, 255)           # #0b0e14 — App-Hintergrund
CYAN = (0, 212, 255, 255)        # #00d4ff — App-Akzent
CYAN_DEEP = (0, 140, 255, 255)   # unterer Verlauf

ICO_SIZES = [16, 24, 32, 48, 64, 128, 256]

HERE = os.path.dirname(os.path.abspath(__file__))


def draw_master() -> Image.Image:
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))

    # --- 1) Tile -------------------------------------------------------------
    m = int(S * 0.055)
    tile = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    td = ImageDraw.Draw(tile)
    td.rounded_rectangle([m, m, S - m, S - m], radius=int(S * 0.22), fill=BG)
    td.rounded_rectangle([m + 2, m + 2, S - m - 2, S - m - 2],
                         radius=int(S * 0.22), outline=(0, 212, 255, 55), width=3)
    img = Image.alpha_composite(img, tile)

    # --- 2) Maus-Koerper (Ellipse, Cyan-Gradient) ----------------------------
    bx0, by0, bx1, by1 = 158, 104, 354, 408
    cx = (bx0 + bx1) // 2

    body = Image.new("L", (S, S), 0)
    ImageDraw.Draw(body).ellipse([bx0, by0, bx1, by1], fill=255)

    grad = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    gpd = ImageDraw.Draw(grad)
    for y in range(S):
        t = max(0.0, min(1.0, (y - by0) / (by1 - by0)))
        col = tuple(int(CYAN[i] + (CYAN_DEEP[i] - CYAN[i]) * t) for i in range(4))
        gpd.line([(0, y), (S, y)], fill=col)
    grad.putalpha(body)
    img = Image.alpha_composite(img, grad)

    # --- 3) Aussparungen: Button-Trennung + Scrollwheel ----------------------
    # Zeichnen ueber die ganze Vorderkante hinaus — das Clipping auf die
    # Koerperform spaeter haelt die Silhouette sauber.
    cut = Image.new("L", (S, S), 0)
    cd = ImageDraw.Draw(cut)

    sw = 20                                        # Trennkeil-Breite
    cd.rounded_rectangle([cx - sw // 2, by0 - 24, cx + sw // 2, 264],
                         radius=sw // 2, fill=255)

    ww, wh = 48, 92                                # Scrollwheel-Schlitz
    wy0 = 132
    cd.rounded_rectangle([cx - ww // 2, wy0, cx + ww // 2, wy0 + wh],
                         radius=ww // 2, fill=255)

    cut = ImageChops.multiply(cut, body)           # an Silhouette clippenn

    cutlayer = Image.new("RGBA", (S, S), BG)
    cutlayer.putalpha(cut)
    img = Image.alpha_composite(img, cutlayer)
    return img


def main() -> None:
    master = draw_master()

    # Tray-Icon: 32x32 (gleiche Zeichnung wie bisher)
    master.resize((32, 32), Image.Resampling.LANCZOS).save(os.path.join(HERE, "tray.png"))

    # App-/Fenster-Icon: 512x512 Master
    master.save(os.path.join(HERE, "icon.png"))

    # Windows-EXE-Icon (Taskleisten-Button): Multi-Size-ICO
    master.save(os.path.join(HERE, "icon.ico"),
                sizes=[(s, s) for s in ICO_SIZES])

    print("geschrieben:", "tray.png (32), icon.png (512), icon.ico", ICO_SIZES)


if __name__ == "__main__":
    main()