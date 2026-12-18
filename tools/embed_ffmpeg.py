import gzip
import os
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SOURCE = os.environ.get("FFMPEG_BIN_DIR", "")
if not SOURCE:
    sys.exit("set FFMPEG_BIN_DIR to the directory containing ffmpeg.exe and the required DLLs")
OUT = os.path.join(ROOT, "vendor", "ffmpeg")
FILES = [
    "ffmpeg.exe",
    "avcodec-62.dll",
    "avdevice-62.dll",
    "avfilter-11.dll",
    "avformat-62.dll",
    "avutil-60.dll",
    "swresample-6.dll",
    "swscale-9.dll",
]

os.makedirs(OUT, exist_ok=True)
total_raw = 0
total_gz = 0
for name in FILES:
    src = os.path.join(SOURCE, name)
    if not os.path.isfile(src):
        sys.exit(f"missing source file: {src}")
    raw = open(src, "rb").read()
    packed = gzip.compress(raw, compresslevel=7, mtime=0)
    with open(os.path.join(OUT, name + ".gz"), "wb") as f:
        f.write(packed)
    total_raw += len(raw)
    total_gz += len(packed)
    print(f"{name}: {len(raw)/1048576:.2f} MB -> {len(packed)/1048576:.2f} MB")

license_text = subprocess.run(
    [os.path.join(SOURCE, "ffmpeg.exe"), "-hide_banner", "-L"],
    capture_output=True,
    text=True,
    encoding="utf-8",
    errors="replace",
).stdout
with open(os.path.join(OUT, "LICENSE.txt"), "w", encoding="utf-8") as f:
    f.write(license_text)
version_text = subprocess.run(
    [os.path.join(SOURCE, "ffmpeg.exe"), "-hide_banner", "-version"],
    capture_output=True,
    text=True,
    encoding="utf-8",
    errors="replace",
).stdout
with open(os.path.join(OUT, "VERSION.txt"), "w", encoding="utf-8") as f:
    f.write(version_text)
print(f"bundle written to {OUT}: {total_raw/1048576:.1f} MB raw -> {total_gz/1048576:.1f} MB compressed")
