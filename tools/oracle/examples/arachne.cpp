// Runs Arachne on a wedge that narrows from 3 mm to a point and prints each junction as x,y,width.
#include "oracle.hpp"
#include "libslic3r/Arachne/WallToolPaths.hpp"
using namespace Slic3r;

int main() {
    Arachne::WallToolPathsParams params;
    params.min_bead_width = 0.34f;
    params.min_feature_size = 0.1f;
    params.wall_transition_length = 0.4f;
    params.wall_transition_filter_deviation = 0.1f;
    const Polygons outline{Polygon::new_scale({{0, 0}, {30, 1.5}, {0, 3}})};
    Arachne::WallToolPaths walls(outline, scale_(0.42), scale_(0.45), 3, 0, 0.2, params);
    for (const auto &lines : walls.generate())
        for (const auto &line : lines) {
            printf("inset %zu %s%s:", line.inset_idx, line.is_odd ? "odd" : "even", line.is_closed ? " closed" : "");
            for (const auto &j : line.junctions)
                printf(" %s,%s,%s", oracle::mm(j.p.x()).c_str(), oracle::mm(j.p.y()).c_str(), oracle::mm(j.w).c_str());
            puts("");
        }
}
