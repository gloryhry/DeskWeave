"""Generate the original DeskWeave calendar mark without external artwork."""
from pathlib import Path
from PIL import Image, ImageDraw

size = 256
image = Image.new("RGBA", (size, size))
draw = ImageDraw.Draw(image)
draw.rounded_rectangle((4, 4, 252, 252), radius=60, fill="#245890")
draw.rounded_rectangle((44, 52, 212, 214), radius=24, fill="#F4F8FF")
draw.rounded_rectangle((44, 52, 212, 108), radius=24, fill="#8AC2FF")
draw.rectangle((44, 80, 212, 106), fill="#8AC2FF")
for x in (84, 172):
    draw.rounded_rectangle((x-7, 36, x+7, 75), radius=7, fill="#E5F1FF")
for y in (133, 164):
    for x in (77, 111, 145):
        draw.rounded_rectangle((x-6, y-6, x+6, y+6), radius=3, fill="#54769E")
draw.rounded_rectangle((164, 153, 194, 185), radius=8, fill="#3D91EF")
destination = Path(__file__).resolve().parents[1] / "apps/desktop/assets"
destination.mkdir(parents=True, exist_ok=True)
image.save(destination / "deskweave.ico", sizes=[(16,16),(24,24),(32,32),(48,48),(64,64),(128,128),(256,256)])
