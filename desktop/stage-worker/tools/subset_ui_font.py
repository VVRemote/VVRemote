"""Regenerate the OFL-licensed menu font with fonttools from Google Fonts.

Input: https://raw.githubusercontent.com/google/fonts/a85815a42757630ce188fdad368c2dfc444d4773/ofl/notosanssc/NotoSansSC%5Bwght%5D.ttf
Usage: python tools/subset_ui_font.py /path/to/NotoSansSC.ttf
"""
from hashlib import sha256
from pathlib import Path
import sys

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont


def main(source):
    root = Path(__file__).resolve().parents[1]
    if sha256(source.read_bytes()).hexdigest() != "a3041811a78c361b1de50f953c805e0244951c21c5bd412f7232ef0d899af0da":
        raise ValueError("Expected the pinned Noto Sans SC variable font")
    messages = (root / "src/ui_messages.h").read_text(encoding="utf8")
    codepoints = {ord(c) for c in messages if ord(c) >= 32}
    codepoints.update(range(32, 127))
    codepoints.update(map(ord, "×…—–·⇧←↑→↓−•"))
    font = TTFont(source, recalcTimestamp=False)
    options = subset.Options()
    options.layout_features = []
    options.name_IDs = [0, 1, 2, 3, 4, 5, 6, 13, 14]
    options.hinting = False
    selector = subset.Subsetter(options)
    selector.populate(unicodes=codepoints)
    selector.subset(font)
    font = instantiateVariableFont(font, {"wght": 450}, inplace=True)
    # Keep the em size readable inside compact controls. Reserve the full
    # vertical extent of every retained glyph, including currency marks.
    glyphs = font["glyf"]
    limits = [glyphs[name] for name in font.getGlyphOrder() if glyphs[name].numberOfContours]
    for glyph in limits:
        glyph.recalcBounds(glyphs)
    font["hhea"].ascent = max(920, *(g.yMax for g in limits))
    font["hhea"].descent = min(-210, *(g.yMin for g in limits))
    for record in font["name"].names:
        if record.nameID in (1, 3, 4, 6):
            record.string = "VVRemoteUI" if record.nameID == 6 else "VV Remote UI"
    missing = {c for c in messages if ord(c) > 127 and ord(c) not in font.getBestCmap()}
    if missing:
        raise ValueError(f"Font is missing menu characters: {missing}")
    dest = root / "assets/VVRemoteUI.ttf"
    dest.parent.mkdir(exist_ok=True)
    font.save(dest)
    print(f"Saved {len(font.getBestCmap())} UI glyphs ({dest.stat().st_size} bytes)")


if __name__ == "__main__":
    main(Path(sys.argv[1]))
