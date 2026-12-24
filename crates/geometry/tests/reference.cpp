// The reference side of reference.rs: reference <operation> <file>, with areas in mm as "oracle.hpp" prints them.
#include "oracle.hpp"

#include <chrono>
#include <fstream>
#include <iostream>
#include <sstream>

#include "libslic3r/Algorithm/RegionExpansion.hpp"
#include "libslic3r/BridgeDetector.hpp"
#include "libslic3r/ClipperUtils.hpp"
#include "libslic3r/ElephantFootCompensation.hpp"
using namespace Slic3r;

static Points read_points(std::istringstream &line) {
    Points out;
    for (std::string pair; line >> pair;) {
        double x, y;
        sscanf(pair.c_str(), "%lf,%lf", &x, &y);
        out.emplace_back(Point::new_scale(x, y));
    }
    return out;
}

int main(int argc, char **argv) {
    const std::string op = argv[1];
    // Two sets of areas for each case.
    std::vector<std::array<ExPolygons, 2>> cases;
    size_t set = 0;
    std::ifstream file(argv[2]);
    for (std::string text; std::getline(file, text);) {
        std::istringstream line(text);
        std::string word;
        line >> word;
        if (word == "case") cases.emplace_back(), set = 0;
        else if (word == "second") set = 1;
        else if (word == "contour") cases.back()[set].emplace_back().contour.points = read_points(line);
        else if (word == "hole") cases.back()[set].back().holes.emplace_back().points = read_points(line);
    }
    double seconds = 0;
    for (auto &[first, second] : cases) {
        printf("case\n");
        auto start = std::chrono::steady_clock::now();
        auto stop = [&] { seconds += std::chrono::duration<double>(std::chrono::steady_clock::now() - start).count(); };
        if (op == "medial_axis") {
            ThickPolylines lines;
            for (const ExPolygon &e : first) e.medial_axis(scale_(0.1), scale_(1.2), &lines);
            stop();
            for (const ThickPolyline &l : lines) {
                printf("line ");
                oracle::print(stdout, l.points);
                printf("widths");
                for (double w : l.width) printf(" %.6f", unscale<double>(w));
                printf("\n");
            }
        } else if (op == "elephant_foot") {
            ExPolygons out = elephant_foot_compensation(first, 0.8, 0.2);
            stop();
            oracle::print(stdout, out);
        } else if (op == "expansion") {
            ExPolygons out;
            for (Polygons &p : Algorithm::expand_expolygons(first, second, scaled<float>(2.), scaled<float>(0.2), 10))
                append(out, union_ex(p));
            stop();
            oracle::print(stdout, out);
        } else if (op == "bridge") {
            BridgeDetector detector(first, second, scale_(0.2));
            const bool found = detector.detect_angle();
            ExPolygons out;
            if (found) out = union_ex(detector.coverage());
            auto [direction, cost] = detect_bridging_direction(to_polygons(first), to_polygons(second));
            stop();
            printf("angles %.6f %.6f %.6f\n", found ? detector.angle : -1., atan2(direction.y(), direction.x()), unscale<double>(cost));
            oracle::print(stdout, out);
        } else if (op == "layer_ops") {
            // What walls and surfaces do to every layer: inset, difference, opening and union.
            ExPolygons inset = offset_ex(first, -float(scale_(0.4)));
            ExPolygons top = diff_ex(inset, second);
            top = opening_ex(top, float(scale_(0.1)));
            ExPolygons all = union_ex(top, intersection_ex(inset, second));
            ExPolygons grown = offset_ex(all, float(scale_(0.4)), jtRound, scale_(0.0025));
            stop();
            oracle::print(stdout, grown);
        }
    }
    printf("seconds %.6f\n", seconds);
}
