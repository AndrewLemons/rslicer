// Slices a model as the reference does: slice.cpp <model.obj> <closing radius> <layer height> <rx> <ry> <rz>
// Prints for each layer its area, then the top and bottom slabs. With a 7th argument, only times the calls on that many
// levels of subdivision.
#include "oracle.hpp"
#include <chrono>
#include "libslic3r/Format/OBJ.hpp"
#include "libslic3r/ClipperUtils.hpp"
#include "libslic3r/Geometry.hpp"
#include "libslic3r/TriangleMeshSlicer.hpp"
using namespace Slic3r;

static indexed_triangle_set subdivide(const indexed_triangle_set &its) {
    indexed_triangle_set out;
    out.vertices = its.vertices;
    std::map<std::pair<int, int>, int> middle;
    auto mid = [&](int a, int b) {
        auto [it, added] = middle.emplace(std::make_pair(std::min(a, b), std::max(a, b)), int(out.vertices.size()));
        if (added) out.vertices.emplace_back(0.5f * (its.vertices[a] + its.vertices[b]));
        return it->second;
    };
    for (const Vec3i32 &t : its.indices) {
        const int ab = mid(t[0], t[1]), bc = mid(t[1], t[2]), ca = mid(t[2], t[0]);
        out.indices.insert(out.indices.end(), {{t[0], ab, ca}, {ab, t[1], bc}, {ca, bc, t[2]}, {ab, bc, ca}});
    }
    return out;
}

int main(int argc, char **argv) {
    TriangleMesh mesh;
    std::string message;
    ObjInfo info;
    if (!load_obj(argv[1], &mesh, info, message)) return 1;
    MeshSlicingParamsEx params;
    params.closing_radius = atof(argv[2]);
    params.trafo = Geometry::rotation_transform(Vec3d(atof(argv[4]), atof(argv[5]), atof(argv[6])));
    const BoundingBoxf3 box = mesh.transformed_bounding_box(params.trafo);
    std::vector<float> zs;
    for (double z = box.min.z() + 0.5 * atof(argv[3]); z < box.max.z(); z += atof(argv[3])) zs.push_back(float(z));

    if (argc > 7) {
        indexed_triangle_set its = mesh.its;
        for (int i = 0; i < atoi(argv[7]); ++i) its = subdivide(its);
        for (int run = 0; run < 3; ++run) {
            auto t0 = std::chrono::steady_clock::now();
            auto layers = slice_mesh_ex(its, zs, params);
            auto t1 = std::chrono::steady_clock::now();
            printf("%zu triangles, %zu layers: %.1f ms\n", its.indices.size(), layers.size(),
                   std::chrono::duration<double, std::milli>(t1 - t0).count());
        }
        return 0;
    }

    const std::vector<ExPolygons> layers = slice_mesh_ex(mesh.its, zs, params);
    std::vector<Polygons> top, bottom;
    slice_mesh_slabs(mesh.its, zs, params.trafo, &top, &bottom, nullptr, [] {});
    for (size_t i = 0; i < zs.size(); ++i) {
        printf("layer %.9g\n", zs[i]);
        oracle::print(stdout, layers[i]);
        printf("top\n");
        oracle::print(stdout, union_ex(top[i]));
        printf("bottom\n");
        oracle::print(stdout, union_ex(bottom[i]));
    }
}
