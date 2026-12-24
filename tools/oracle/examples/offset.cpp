// Offsets a square with a hole by argv[1] mm and prints the result.
#include "oracle.hpp"
#include "libslic3r/ClipperUtils.hpp"
using namespace Slic3r;

int main(int argc, char **argv) {
    const double delta = argc > 1 ? atof(argv[1]) : -0.4;
    ExPolygon shape(Polygon::new_scale({{0, 0}, {20, 0}, {20, 20}, {0, 20}}));
    shape.holes.push_back(Polygon::new_scale({{8, 8}, {8, 12}, {12, 12}, {12, 8}}));
    oracle::print(stdout, offset_ex(shape, float(scale_(delta))));
}
