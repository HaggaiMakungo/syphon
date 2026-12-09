"""Cut fixed-weight copies of the bundled variable fonts.

Avalonia ignores variable-font weight axes, so bold and semibold need real faces.
Run from the repository root after the source fonts change.
Zalando reserves its name under the OFL, so that copy must not be called Zalando.
"""
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

SOURCE = "src/Syphon.App/Assets/Fonts/"
TARGET = "src/Syphon.App/Assets/Fonts/Static/"
FACES = [
    ("chivo.ttf", "Syphon Chivo", "Regular", 400),
    ("chivo.ttf", "Syphon Chivo", "Bold", 700),
    ("zalandosansexpanded.ttf", "Syphon Display", "SemiBold", 600),
]

for filename, family, style, weight in FACES:
    font = instantiateVariableFont(TTFont(SOURCE + filename), {"wght": weight})
    names = font["name"]
    values = {1: family, 2: style, 4: f"{family} {style}", 6: f"{family.replace(' ', '')}-{style}", 16: family, 17: style}
    names.names = [n for n in names.names if n.nameID not in values and n.nameID not in (3, 21, 22, 25)]
    for name_id, value in values.items():
        names.setName(value, name_id, 3, 1, 0x409)
    font["OS/2"].usWeightClass = weight
    font["OS/2"].fsSelection = (font["OS/2"].fsSelection & ~0x61) | (0x20 if style == "Bold" else 0x40 if style == "Regular" else 0)
    font["head"].macStyle = 1 if style == "Bold" else 0
    font.save(f"{TARGET}{family.replace(' ', '')}-{style}.ttf")
