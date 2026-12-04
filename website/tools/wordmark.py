import sys
import uharfbuzz as hb
from fontTools.ttLib import TTFont
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.boundsPen import BoundsPen

font_path, text, out = sys.argv[1], sys.argv[2], sys.argv[3]
blob = hb.Blob.from_file_path(font_path)
face = hb.Face(blob)
f = hb.Font(face)
buf = hb.Buffer()
buf.add_str(text)
buf.guess_segment_properties()
hb.shape(f, buf, {"liga": True, "calt": True, "kern": True, "curs": True})
tt = TTFont(font_path)
gs = tt.getGlyphSet()
order = tt.getGlyphOrder()
pen = SVGPathPen(gs, ntos=lambda v: f"{v:.0f}" if float(v).is_integer() else f"{v:.1f}")
bp = BoundsPen(gs)
x = 0
for info, pos in zip(buf.glyph_infos, buf.glyph_positions):
    name = order[info.codepoint]
    dx, dy = x + pos.x_offset, pos.y_offset
    t = (1, 0, 0, -1, dx, -dy)
    gs[name].draw(TransformPen(pen, t))
    gs[name].draw(TransformPen(bp, t))
    x += pos.x_advance
    print(name, pos.x_advance, pos.x_offset, pos.y_offset, file=sys.stderr)
xmin, ymin, xmax, ymax = bp.bounds
pad = 4
vb = f"{xmin-pad:.0f} {ymin-pad:.0f} {xmax-xmin+2*pad:.0f} {ymax-ymin+2*pad:.0f}"
svg = (
    f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vb}" fill="currentColor">'
    f'<path d="{pen.getCommands()}"/></svg>\n'
)
open(out, "w").write(svg)
print(vb, len(svg), file=sys.stderr)
