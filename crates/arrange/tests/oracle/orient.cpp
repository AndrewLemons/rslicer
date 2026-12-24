// Orients meshes as OrcaSlicer's `--orient 1` does, prints the direction that ends up on top and writes the result:
// orient.cpp <out> model.stl ...
#include <chrono>
#include <filesystem>
#include <iostream>

#include "libslic3r/Orient.hpp"
#include "oracle.hpp"

using namespace Slic3r;

int main(int argc, char **argv) {
    std::cout.setstate(std::ios::failbit); // it prints every candidate
    for (int i = 2; i < argc; ++i) {
        Model model = Model::read_from_file(argv[i]);
        ModelObject *object = model.objects.front();
        if (object->instances.empty()) object->add_instance();
        auto start = std::chrono::steady_clock::now();
        orientation::orient(object->instances.front());
        double ms = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - start).count();
        TriangleMesh mesh = object->mesh();
        const Vec3d up = object->instances.front()->get_matrix_no_offset().linear().transpose() * Vec3d::UnitZ();
        const std::string name = std::filesystem::path(argv[i]).stem().string();
        printf("%s: %.1f ms, up %.3f %.3f %.3f\n", name.c_str(), ms, up.x(), up.y(), up.z());
        mesh.write_ascii((std::string(argv[1]) + "/" + name + "-orca.stl").c_str());
    }
}
