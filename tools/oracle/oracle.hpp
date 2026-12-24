// Helpers for oracle snippets: loading inputs as the CLI does, and printing geometry in mm (exact to 1 nm).
#pragma once
#include <cstdio>
#include <string>

#include <boost/algorithm/string/predicate.hpp>

#include "libslic3r/libslic3r.h"
#include "libslic3r/ExPolygon.hpp"
#include "libslic3r/ExtrusionEntityCollection.hpp"
#include "libslic3r/Layer.hpp"
#include "libslic3r/Model.hpp"
#include "libslic3r/Print.hpp"
#include "libslic3r/PrintConfig.hpp"
#include "libslic3r/Utils.hpp"

namespace oracle {
using namespace Slic3r;

inline std::string mm(coord_t v) {
    char buffer[32];
    snprintf(buffer, sizeof buffer, "%.6f", unscale<double>(v));
    return buffer;
}
inline void print(FILE *out, const Point &p) { fprintf(out, "%s,%s", mm(p.x()).c_str(), mm(p.y()).c_str()); }
inline void print(FILE *out, const Points &points) {
    for (size_t i = 0; i < points.size(); ++i) {
        if (i) fputc(' ', out);
        print(out, points[i]);
    }
    fputc('\n', out);
}
inline void print(FILE *out, const ExPolygon &e, const std::string &indent = "") {
    fprintf(out, "%scontour ", indent.c_str());
    print(out, e.contour.points);
    for (const Polygon &hole : e.holes) {
        fprintf(out, "%shole ", indent.c_str());
        print(out, hole.points);
    }
}
inline void print(FILE *out, const ExPolygons &es, const std::string &indent = "") {
    for (const ExPolygon &e : es) print(out, e, indent);
}
inline void print(FILE *out, const ExtrusionEntity &entity, const std::string &indent = "") {
    auto path = [&](const ExtrusionPath &p, const std::string &in) {
        fprintf(out, "%spath %s w=%.6g h=%.6g mm3/mm=%.8g: ", in.c_str(), ExtrusionEntity::role_to_string(p.role()).c_str(),
                p.width, p.height, p.mm3_per_mm);
        Points points;
        for (const auto &q : p.polyline.points) points.emplace_back(q.x(), q.y());
        print(out, points);
    };
    if (auto *c = dynamic_cast<const ExtrusionEntityCollection *>(&entity)) {
        fprintf(out, "%scollection%s\n", indent.c_str(), c->no_sort ? " no_sort" : "");
        for (const ExtrusionEntity *e : c->entities) print(out, *e, indent + "  ");
    } else if (auto *l = dynamic_cast<const ExtrusionLoop *>(&entity)) {
        fprintf(out, "%sloop\n", indent.c_str());
        for (const ExtrusionPath &p : l->paths) path(p, indent + "  ");
    } else if (auto *m = dynamic_cast<const ExtrusionMultiPath *>(&entity)) {
        fprintf(out, "%smultipath\n", indent.c_str());
        for (const ExtrusionPath &p : m->paths) path(p, indent + "  ");
    } else if (auto *p = dynamic_cast<const ExtrusionPath *>(&entity)) {
        path(*p, indent);
    }
}

// Complete settings from the config block of a G-code file.
inline DynamicPrintConfig config_from_gcode(const std::string &path) {
    DynamicPrintConfig config = DynamicPrintConfig::full_print_config();
    config.load_from_gcode_file(path, ForwardCompatibilitySubstitutionRule::Enable);
    config.normalize_fdm();
    // The block holds the flush matrix with the multiplier already applied.
    auto &multipliers = config.option<ConfigOptionFloats>("flush_multiplier", true)->values;
    std::fill(multipliers.begin(), multipliers.end(), 1.);
    return config;
}

// One mesh file per object, each dropped on the bed in the middle, where the CLI's arranger puts a lone object.
// 3MF projects keep their own placement.
inline Model load_model(const std::string &path, const DynamicPrintConfig &config) {
    DynamicPrintConfig ignored;
    ConfigSubstitutionContext substitutions(ForwardCompatibilitySubstitutionRule::Enable);
    const bool project = boost::iends_with(path, ".3mf");
    LoadStrategy strategy = project ? LoadStrategy::LoadModel | LoadStrategy::LoadConfig | LoadStrategy::AddDefaultInstances
                                    : LoadStrategy::AddDefaultInstances;
    Model model = Model::read_from_file(path, &ignored, &substitutions, strategy);
    for (ModelObject *object : model.objects) object->ensure_on_bed();
    if (!project) {
        BoundingBoxf bed(config.option<ConfigOptionPoints>("printable_area")->values);
        model.center_instances_around_point(bed.center());
    }
    return model;
}

inline void apply(Print &print, const Model &model, DynamicPrintConfig config) {
    print.is_BBL_printer() = boost::starts_with(config.opt_string("printer_model", true), "Bambu Lab");
    print.apply(model, config);
}
} // namespace oracle
