"""Prints the text of a release's page: the logo, a button for each file, and what is new, from CHANGELOG.md.
py tools/release-notes.py v1.0.0"""
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
SITE = "https://github.com/MidnightKingg/Umbercast"
BUTTONS = {
    "windows": ("Windows (.exe)", "Setup.exe"),
    "linux-deb": ("Linux (.deb)", "Linux-x86_64.deb"),
    "linux-tar": ("Linux (.tar.gz)", "Linux-x86_64.tar.gz"),
    "mac": ("Mac (.dmg)", "Mac-arm64.dmg"),
}

tag = sys.argv[1]
version = tag.removeprefix("v")
pictures = f"{SITE}/raw/{tag}/assets"
versions = re.split(r"^## ", (ROOT / "CHANGELOG.md").read_text(encoding="utf-8"), flags=re.M)[1:]
new = next((one.partition("\n")[2].strip() for one in versions if one.split()[0] == version), "")
if not new:
    sys.exit(f"CHANGELOG.md does not say what is new in {version}")
# GitHub would end the line wherever the list does.
new = re.sub(r"\n  (?=\S)", " ", new)
# Umbercast shows this text too, and leaves out the lines that begin with "<": so a picture is never in one with words.
new = re.sub(r"^### (Windows|Linux|Mac)$", lambda part: f'<img align="left" src="{pictures}/release/{part[1].lower()}.svg" width="26" alt="">\n\n{part[0]}', new, flags=re.M)

print(f'<p align="center"><img src="{pictures}/logo.svg" width="96" alt=""></p>\n<p align="center">')
for picture, (name, file) in BUTTONS.items():
    print(f'<a href="{SITE}/releases/download/{tag}/Umbercast-{version}-{file}"><img src="{pictures}/release/download-{picture}.svg" alt="Download for {name}"></a>')
print(f"</p>\n\n{new}")
