// Prepares a model for seam visibility as the reference does: seam_samples.cpp <model.obj> <triangles> <samples>
// Prints the vertices and triangles that remain, then the samples and their triangles.
#include "oracle.hpp"
#include "libslic3r/Format/OBJ.hpp"
#include "libslic3r/ShortEdgeCollapse.hpp"
#include "libslic3r/TriangleSetSampling.hpp"
using namespace Slic3r;

int main(int argc, char **argv) {
    TriangleMesh mesh;
    std::string message;
    ObjInfo info;
    if (!load_obj(argv[1], &mesh, info, message)) return 1;
    indexed_triangle_set its = mesh.its;
    its_short_edge_collpase(its, atoi(argv[2]));
    for (const auto &v : its.vertices) printf("v %.9g %.9g %.9g\n", v.x(), v.y(), v.z());
    for (const auto &t : its.indices) printf("f %d %d %d\n", t[0], t[1], t[2]);
    const TriangleSetSamples samples = sample_its_uniform_parallel(atoi(argv[3]), its);
    for (size_t i = 0; i < samples.positions.size(); ++i)
        printf("s %.9g %.9g %.9g %zu\n", samples.positions[i].x(), samples.positions[i].y(), samples.positions[i].z(), samples.triangle_indices[i]);
}
