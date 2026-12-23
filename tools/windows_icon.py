"""Build-only: draw the converter's camera/aperture mark at icon resolutions."""
from pathlib import Path
from PIL import Image, ImageDraw

root = Path(__file__).resolve().parents[1]
(root / "build").mkdir(exist_ok=True)
icon = Image.new("RGBA", (256, 256))
draw = ImageDraw.Draw(icon)
draw.rounded_rectangle((4, 4, 251, 251), 56, fill="#193343")
draw.rounded_rectangle((37, 68, 219, 197), 26, fill="#ebf5f4")
draw.rounded_rectangle((76, 49, 142, 90), 13, fill="#ebf5f4")
draw.ellipse((70, 76, 182, 188), fill="#193343")
draw.ellipse((85, 91, 167, 173), fill="#27c4ce")
draw.ellipse((102, 108, 150, 156), fill="#193343")
draw.ellipse((185, 83, 203, 101), fill="#e46729")
icon.save(root / "build/app.ico", sizes=[(s, s) for s in (16, 24, 32, 48, 64, 128, 256)])
