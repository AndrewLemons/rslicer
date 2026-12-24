// Paints a model as the reference does: paint.cpp <model.obj> <kind> <radius> <strokes>
// Each stroke is seven numbers: the triangle, then where the brush starts and ends in the mesh. The state counts up from 1.
// Prints each painted triangle with its text in 3MF files.
#include "oracle.hpp"
#include "libslic3r/Format/OBJ.hpp"
#include "libslic3r/Model.hpp"
#include "libslic3r/TriangleSelector.hpp"
using namespace Slic3r;

int main(int argc, char **argv) {
    TriangleMesh mesh;
    std::string message;
    ObjInfo info;
    if (!load_obj(argv[1], &mesh, info, message)) return 1;
    TriangleSelector selector(mesh);
    const bool disc = std::string(argv[2]) == "disc";
    const auto type = disc ? TriangleSelector::CIRCLE : TriangleSelector::SPHERE;
    const Transform3d id = Transform3d::Identity();
    int state = 0;
    for (int i = 4; i + 6 < argc; i += 7) {
        auto at = [&](int k) { return Vec3f(atof(argv[i + k]), atof(argv[i + k + 1]), atof(argv[i + k + 2])); };
        const Vec3f a = at(1), b = at(4), eye = a + 3.f * (a - mesh.bounding_box().center().cast<float>());
        auto cursor = a == b ? TriangleSelector::SinglePointCursor::cursor_factory(a, eye, atof(argv[3]), type, id, {})
                             : TriangleSelector::DoublePointCursor::cursor_factory(a, b, eye, atof(argv[3]), type, id, {});
        selector.select_patch(atoi(argv[i]), std::move(cursor), EnforcerBlockerType(++state), id, true);
    }
    const auto data = selector.serialize();
    for (size_t i = 0; i < data.triangles_to_split.size(); ++i) {
        const size_t from = data.triangles_to_split[i].bitstream_start_idx;
        const size_t to   = i + 1 < data.triangles_to_split.size() ? data.triangles_to_split[i + 1].bitstream_start_idx : data.bitstream.size();
        std::string text;
        for (size_t bit = from; bit < to; bit += 4) {
            int digit = 0;
            for (int k = 0; k < 4; ++k) digit |= int(data.bitstream[bit + k]) << k;
            text.insert(text.begin(), "0123456789ABCDEF"[digit]);
        }
        printf("%d %s\n", data.triangles_to_split[i].triangle_idx, text.c_str());
    }
}
