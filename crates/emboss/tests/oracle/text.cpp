// The outlines of a text in mm, one ring per line: text.cpp <font> <text> <size> <char gap> <line gap> <boldness> <skew>
// <horizontal> <vertical>
#include <cstdio>
#include <cstdlib>
#include "libslic3r/Emboss.hpp"

using namespace Slic3r;

int main(int argc, char **argv) {
    if (argc != 10) return 1;
    Emboss::FontFileWithCache font(Emboss::create_font_file(argv[1]));
    FontProp style((float) atof(argv[3]));
    if (int v = atoi(argv[4])) style.char_gap = v;
    if (int v = atoi(argv[5])) style.line_gap = v;
    if (float v = (float) atof(argv[6])) style.boldness = v;
    if (float v = (float) atof(argv[7])) style.skew = v;
    style.align = FontProp::Align((FontProp::HorizontalAlign) atoi(argv[8]), (FontProp::VerticalAlign) atoi(argv[9]));
    double scale = Emboss::get_text_shape_scale(style, *font.font_file);
    HealedExPolygons shapes = Emboss::text2shapes(font, argv[2], style);
    auto print = [scale](const Polygon &ring) {
        for (const Point &p : ring.points) printf("%.6f %.6f ", p.x() * scale, p.y() * scale);
        printf("\n");
    };
    for (const ExPolygon &shape : shapes.expolygons) {
        print(shape.contour);
        for (const Polygon &hole : shape.holes) print(hole);
    }
}
