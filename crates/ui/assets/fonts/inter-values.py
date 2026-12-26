"""Makes InterValues.ttf from InterVariable.ttf (Inter 4.1). Not part of the build: the result is checked in.

    python3 -m venv venv && venv/bin/pip install fonttools==4.60.1 && venv/bin/python inter-values.py

egui shapes text without a way to turn OpenType features on, so the two that values need are written into the character
map: figures of equal width (`tnum`, for the ten digits only, because equally wide points would tear "0.20" apart), and
the shapes that keep I, l and 1 apart (`ss04`, which is `ss02` without the slashed zero). It holds the Latin letters and
signs that values use, weights 400 to 700; everything else comes from InterVariable.ttf.
"""

from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

here = Path(__file__).parent
font = TTFont(here / "InterVariable.ttf")
gsub = font["GSUB"].table


def substitutions(tag):
    record = next(r for r in gsub.FeatureList.FeatureRecord if r.FeatureTag == tag)
    pairs = {}
    for index in record.Feature.LookupListIndex:
        for table in gsub.LookupList.Lookup[index].SubTable:
            pairs |= getattr(table, "ExtSubTable", table).mapping
    return pairs


letters, figures = substitutions("ss04"), substitutions("tnum")
for table in font["cmap"].tables:
    if table.isUnicode() and table.format != 14:
        for code, name in list(table.cmap.items()):
            is_digit = ord("0") <= code <= ord("9")
            table.cmap[code] = (figures if is_digit else letters).get(name, name)

options = subset.Options(layout_features=["kern", "mark", "mkmk", "ccmp"], glyph_names=False, notdef_outline=True)
options.name_IDs = ["*"]
subsetter = subset.Subsetter(options)
signs = "–—‘’“”…·•′″‰€→←↑↓×÷−±≤≥≈µ°²³"
subsetter.populate(unicodes=[*range(0x20, 0x7F), *range(0xA0, 0x180), *map(ord, signs)])
subsetter.subset(font)
font = instancer.instantiateVariableFont(font, {"opsz": 14, "wght": (400, 700)})
for record in font["name"].names:
    if record.nameID in (1, 4, 6, 16):
        name = "InterValues" if record.nameID == 6 else "Inter Values"
        font["name"].setName(name, record.nameID, record.platformID, record.platEncID, record.langID)
font.save(here / "InterValues.ttf")
