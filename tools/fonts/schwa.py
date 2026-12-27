"""Adds the letters ə and Ə, which Azerbaijani needs, to the fonts in `fonts/`.

    pip install fonttools; python3 tools/fonts/schwa.py

ə is the font's own e, turned around its middle. Ə is a lighter e, turned and enlarged to the height of
the capitals: enlarging the plain one would make its strokes too heavy. Lighter means going on in the
direction from SemiBold to Regular, which works as the outlines of the weights have the same points.
A font that has the letters already is left alone.
"""
import array, copy, os
from fontTools.ttLib import TTFont
from fontTools.ttLib.tables._g_l_y_f import GlyphCoordinates

HERE = os.path.dirname(os.path.abspath(__file__)) + '/../../fonts/'
WEIGHTS = ['InstrumentSans-Regular.ttf', 'InstrumentSans-Medium.ttf', 'InstrumentSans-SemiBold.ttf']
SINGLE = ['RedHatDisplay-SemiBold.ttf', 'RedHatMono-Regular.ttf']

def glyph(font, letter): return font['glyf'][font.getBestCmap()[ord(letter)]]
def stem(font, letter): g = glyph(font, letter); return g.xMax - g.xMin

def add(font, letter, name, points, advance):
    g = copy.deepcopy(glyph(font, 'e'))
    g.coordinates = GlyphCoordinates([(round(x), round(y)) for x, y in points])
    g.program.fromBytecode(array.array('B'))  # The hints were for the letter the right way up.
    font['glyf'][name] = g
    g.recalcBounds(font['glyf'])
    font['hmtx'][name] = (advance, g.xMin)
    for table in font['cmap'].tables:
        if table.isUnicode(): table.cmap[ord(letter)] = name
    if 'GDEF' in font and font['GDEF'].table.GlyphClassDef: font['GDEF'].table.GlyphClassDef.classDefs[name] = 1

def turned(points, left, right, bottom, top):
    """The points turned by half a circle and fitted into a box."""
    xs, ys = [x for x, _ in points], [y for _, y in points]
    w, h = (right - left) / (max(xs) - min(xs)), (top - bottom) / (max(ys) - min(ys))
    return [(left + (max(xs) - x) * w, bottom + (max(ys) - y) * h) for x, y in points]

def capital(font, points):
    e, big = glyph(font, 'e'), glyph(font, 'O')
    advance, left = font['hmtx'][font.getBestCmap()[ord('O')]]
    # As much narrower than O as e is than o.
    width = (big.xMax - big.xMin) * min(1, (e.xMax - e.xMin) / stem(font, 'o'))
    return turned(points, left, left + width, big.yMin, big.yMax), round(left * 2 + width)

def main():
    fonts = {name: TTFont(HERE + name) for name in WEIGHTS + SINGLE}
    plain = {name: list(glyph(f, 'e').coordinates) for name, f in fonts.items()}
    light, heavy = fonts[WEIGHTS[0]], fonts[WEIGHTS[-1]]
    for name, font in fonts.items():
        if ord('ə') in font.getBestCmap(): print(name, 'has them'); continue
        e = glyph(font, 'e'); points = plain[name]
        if name in WEIGHTS:
            grows = (glyph(font, 'O').yMax - glyph(font, 'O').yMin) / (e.yMax - e.yMin)
            t = (stem(font, 'I') / grows - stem(light, 'l')) / (stem(heavy, 'l') - stem(light, 'l'))
            points = [(a + (c - a) * t, b + (d - b) * t) for (a, b), (c, d) in zip(plain[WEIGHTS[0]], plain[WEIGHTS[-1]])]
        big = capital(font, points)
        advance = font['hmtx'][font.getBestCmap()[ord('e')]][0]
        # Turned within its own width, so that the space on both sides trades places too.
        small = [(advance - x, e.yMin + e.yMax - y) for x, y in plain[name]]
        add(font, 'ə', 'uni0259', small, advance); add(font, 'Ə', 'uni018F', *big)
        font.save(HERE + name); print(name, 'done')

if __name__ == '__main__': main()
