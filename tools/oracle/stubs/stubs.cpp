// Replacements for the parts of libslic3r that need OpenCASCADE, OpenCV, OpenVDB, Assimp or Draco. None take part in
// slicing. Loaders report failure; the rest throws, so a snippet that reaches one finds out.
#include <stdexcept>

// The app instantiates NanoSVG in its GUI sources.
#define NANOSVG_IMPLEMENTATION
#define NANOSVGRAST_IMPLEMENTATION
#include "nanosvg/nanosvg.h"
#include "nanosvg/nanosvgrast.h"

#include "libslic3r/Format/AssimpImport.hpp"
#include "libslic3r/Format/DRC.hpp"
#include "libslic3r/Format/STEP.hpp"
#include "libslic3r/Format/svg.hpp"
#include "libslic3r/Model.hpp"
#include "libslic3r/SLA/Hollowing.hpp"
#include "libslic3r/TexturePainting.hpp"

#define NOT_BUILT throw std::logic_error(std::string(__func__) + " is stubbed out in the oracle build")

namespace Slic3r {
bool load_svg(const char *, Model *, std::string &) { NOT_BUILT; }
bool load_assimp_textured_model(const std::string &, TexturedMesh &, std::string *) { NOT_BUILT; }
bool load_drc(const char *, TriangleMesh *) { NOT_BUILT; }
bool load_drc(const char *, Model *, const char *) { NOT_BUILT; }
bool store_drc(const char *, TriangleMesh *, int, int) { NOT_BUILT; }
bool store_drc(const char *, ModelObject *, int, int) { NOT_BUILT; }
bool store_drc(const char *, Model *, int, int) { NOT_BUILT; }

bool load_step(const char *, Model *, bool &, double, double, bool, ImportStepProgressFn, StepIsUtf8Fn, long &) { NOT_BUILT; }
Step::Step(boost::filesystem::path, ImportStepProgressFn, StepIsUtf8Fn) { NOT_BUILT; }
Step::Step(std::string, ImportStepProgressFn, StepIsUtf8Fn) { NOT_BUILT; }
Step::~Step() {}
Step::Step_Status Step::load() { NOT_BUILT; }
Step::Step_Status Step::mesh(Model *, bool &, bool, double, double) { NOT_BUILT; }
void Step::clean_mesh_data() {}
unsigned int Step::get_triangle_num(double, double) { NOT_BUILT; }
unsigned int Step::get_triangle_num_tbb(double, double) { NOT_BUILT; }

bool texture_to_painting(const TexturedMesh &, PaintedMesh &, const TexturePaintingSettings &, PaintProgressCallback, PaintCancelCallback) { NOT_BUILT; }
bool face_colors_to_painting(const TexturedMesh &, PaintedMesh &, const TexturePaintingSettings &, PaintProgressCallback, PaintCancelCallback) { NOT_BUILT; }
std::vector<FilamentMatch> match_clusters_to_filaments(const std::vector<std::array<std::size_t, 3>> &, const std::vector<std::array<float, 4>> &, const std::vector<std::string> &) { NOT_BUILT; }
bool apply_painted_mesh_to_volume(const PaintedMesh &, const std::vector<FilamentMatch> &, ModelVolume &) { NOT_BUILT; }

namespace sla {
struct Interior { indexed_triangle_set mesh; };
void InteriorDeleter::operator()(Interior *p) { delete p; }
indexed_triangle_set &get_mesh(Interior &i) { return i.mesh; }
const indexed_triangle_set &get_mesh(const Interior &i) { return i.mesh; }
bool DrainHole::operator==(const DrainHole &o) const { return pos == o.pos && normal == o.normal && radius == o.radius && height == o.height; }
bool DrainHole::is_inside(const Vec3f &) const { NOT_BUILT; }
bool DrainHole::get_intersections(const Vec3f &, const Vec3f &, std::array<std::pair<float, Vec3d>, 2> &) const { NOT_BUILT; }
indexed_triangle_set DrainHole::to_mesh() const { NOT_BUILT; }
InteriorPtr generate_interior(const TriangleMesh &, const HollowingConfig &, const JobController &) { NOT_BUILT; }
void hollow_mesh(TriangleMesh &, const HollowingConfig &, int) { NOT_BUILT; }
void hollow_mesh(TriangleMesh &, const Interior &, int) { NOT_BUILT; }
void remove_inside_triangles(TriangleMesh &, const Interior &, const std::vector<bool> &) { NOT_BUILT; }
double get_distance(const Vec3f &, const Interior &) { NOT_BUILT; }
void cut_drainholes(std::vector<ExPolygons> &, const std::vector<float> &, float, const DrainHoles &, std::function<void(void)>) { NOT_BUILT; }
} // namespace sla
} // namespace Slic3r

bool obj_color_deal_algo(std::vector<Slic3r::RGBA> &, std::vector<Slic3r::RGBA> &, std::vector<int> &, char &, int) { NOT_BUILT; }
