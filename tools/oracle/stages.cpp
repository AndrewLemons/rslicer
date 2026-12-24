// Slices like the CLI and writes every intermediate stage as text, using the plugin hook Orca has after each step.
// Usage: stages <settings.gcode> <output dir> <model>...   (dump.sh fills these in for a parity case)
#include <filesystem>

#include "oracle.hpp"
#include "libslic3r/GCode/ToolOrdering.hpp"
#include "libslic3r/Surface.hpp"
using namespace Slic3r;

static const char *SURFACES[] = {"top", "bottom", "bottom_bridge", "after_external_bridge", "internal", "internal_solid",
                                 "internal_bridge", "second_internal_bridge", "internal_void", "perimeter"};

static void surfaces(FILE *out, const char *name, const SurfaceCollection &collection) {
    for (const Surface &s : collection.surfaces) {
        fprintf(out, "    %s %s", name, SURFACES[s.surface_type]);
        if (s.bridge_angle >= 0) fprintf(out, " angle=%.6f", s.bridge_angle);
        fputc('\n', out);
        oracle::print(out, s.expolygon, "      ");
    }
}

static void dump(const std::string &dir, Print &print, const PrintObject *object, SlicingPipelineStepPlugin step) {
    static const char *NAMES[] = {"1-slices", "2-perimeters", "3-curled", "4-fill-surfaces", "5-fills", "6-ironing",
                                  "7-contouring", "8-support", "", "", "9-tools", "10-skirt-brim", ""};
    using Step = SlicingPipelineStepPlugin;
    const std::string name = NAMES[int(step)];
    if (name.empty()) return;
    std::string prefix;
    if (object) {
        const auto objects = print.objects();
        prefix = "object" + std::to_string(std::find(objects.begin(), objects.end(), object) - objects.begin()) + "-";
    }
    FILE *out = fopen((dir + "/" + prefix + name + ".txt").c_str(), "w");
    if (step == Step::psWipeTower) {
        for (const LayerTools &tools : const_cast<ToolOrdering &>(print.get_tool_ordering()).layer_tools()) {
            fprintf(out, "z=%.6f tools", tools.print_z);
            for (unsigned tool : tools.extruders) fprintf(out, " %u", tool);
            fprintf(out, " tower=%d\n", int(tools.has_wipe_tower));
        }
    } else if (step == Step::psSkirtBrim) {
        fputs("skirt\n", out);
        oracle::print(out, print.skirt(), "  ");
        for (auto &[id, brim] : print.get_brimMap()) {
            fputs("brim\n", out);
            oracle::print(out, brim, "  ");
        }
    } else if (step == Step::posSupportMaterial) {
        for (const SupportLayer *layer : object->support_layers()) {
            fprintf(out, "support layer %zu z=%.6f h=%.6f\n", layer->id(), layer->print_z, layer->height);
            fputs("  islands\n", out);
            oracle::print(out, layer->support_islands, "    ");
            oracle::print(out, layer->support_fills, "  ");
        }
    } else {
        for (const Layer *layer : object->layers()) {
            fprintf(out, "layer %zu z=%.6f h=%.6f slice_z=%.6f\n", layer->id(), layer->print_z, layer->height, layer->slice_z);
            if (step == Step::posSlice) {
                fputs("  islands\n", out);
                oracle::print(out, layer->lslices, "    ");
            }
            for (size_t r = 0; r < layer->region_count(); ++r) {
                const LayerRegion &region = *layer->get_region(int(r));
                fprintf(out, "  region %zu\n", r);
                if (step == Step::posSlice) surfaces(out, "slice", region.slices);
                if (step == Step::posPerimeters) {
                    oracle::print(out, region.perimeters, "    ");
                    oracle::print(out, region.thin_fills, "    thin ");
                    fputs("    fill area\n", out);
                    oracle::print(out, region.fill_expolygons, "      ");
                    fputs("    fill area without overlap\n", out);
                    oracle::print(out, region.fill_no_overlap_expolygons, "      ");
                }
                if (step == Step::posPrepareInfill) surfaces(out, "fill", region.fill_surfaces);
                if (step == Step::posInfill || step == Step::posIroning || step == Step::posContouring)
                    oracle::print(out, region.fills, "    ");
            }
            if (step == Step::posEstimateCurledExtrusions)
                for (const auto &line : layer->curled_lines) {
                    fprintf(out, "  curled %.4f: ", line.curled_height);
                    oracle::print(out, Points{line.a, line.b});
                }
        }
    }
    fclose(out);
}

int main(int argc, char **argv) {
    if (argc < 4) {
        fprintf(stderr, "usage: stages <settings.gcode> <output dir> <model>...\n");
        return 2;
    }
    set_logging_level(1);
    set_resources_dir(ORCA_RESOURCES);
    const std::string dir = argv[2];
    std::filesystem::create_directories(dir);
    set_temporary_dir(dir);

    DynamicPrintConfig config = oracle::config_from_gcode(argv[1]);
    // Any value switches the hook on.
    config.set_key_value("slicing_pipeline_plugin", new ConfigOptionStrings({"stages"}));
    Print::set_slicing_pipeline_hook_fn(
        [&](Print &print, const PrintObject *object, SlicingPipelineStepPlugin step) { dump(dir, print, object, step); });

    Model model = oracle::load_model(argv[3], config);
    for (int i = 4; i < argc; ++i)
        for (const ModelObject *object : oracle::load_model(argv[i], config).objects) model.add_object(*object);
    Print print;
    oracle::apply(print, model, config);
    const StringObjectException error = print.validate();
    if (!error.string.empty()) fprintf(stderr, "validate: %s\n", error.string.c_str());
    print.process();
    GCodeProcessorResult result;
    print.export_gcode(dir + "/plate_1.gcode", &result, nullptr);
}
