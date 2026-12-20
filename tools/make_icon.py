from PIL import Image
import os

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SOURCE = os.path.join(ROOT, "assets", "app-icon.png")
TARGET = os.path.join(ROOT, "assets", "app.ico")
SIZES = [256, 128, 64, 48, 32, 24, 16]

image = Image.open(SOURCE).convert("RGBA")
image.save(TARGET, format="ICO", sizes=[(size, size) for size in SIZES])
print(f"generated {TARGET} from {SOURCE} ({len(SIZES)} sizes)")
