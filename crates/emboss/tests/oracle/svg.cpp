// The united fills and strokes of SVG files in mm, not centered: svg.cpp <file>...
// For each file its name, then one ring per line.
#include <cstdio>
#include "libslic3r/ClipperUtils.hpp"
#include "libslic3r/NSVGUtils.hpp"

using namespace Slic3r;

int main(int argc, char **argv) {
    for (int i = 1; i < argc; ++i) {
        printf("file %s\n", argv[i]);
        NSVGimage_ptr image = nsvgParseFromFile(argv[i]);
        if (!image) continue;
        ExPolygons all;
        for (const ExPolygonsWithId &shape : create_shape_with_ids(*image, NSVGLineParams{4e8}))
            append(all, shape.expoly);
        auto print = [](const Polygon &ring) {
            for (const Point &p : ring.points) printf("%.6f %.6f ", unscale<double>(p.x()), unscale<double>(p.y()));
            printf("\n");
        };
        for (const ExPolygon &shape : union_ex(all)) {
            print(shape.contour);
            for (const Polygon &hole : shape.holes) print(hole);
        }
    }
}
