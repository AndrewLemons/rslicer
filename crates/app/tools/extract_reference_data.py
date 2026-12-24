#!/usr/bin/env python3
"""Regenerates the mock engine's catalogue from the reference checkout.

Development tool only. Writes crates/app/assets/{settings,machines}.json. Once `rslicer-config` and
`rslicer-presets` feed the app, only the page layout in settings.json is still ours to maintain.

    python3 crates/app/tools/extract_reference_data.py
"""
import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
REF = ROOT / ".reference/orca-v2.5.4"
OUT = ROOT / "crates/app/assets"
STR = r'"((?:[^"\\]|\\.)*)"'


def unescape(s):
    s = re.sub(r'\\u([0-9a-fA-F]{4})', lambda m: chr(int(m.group(1), 16)), s)
    return s.replace('\\n', '\n').replace('\\"', '"').replace("\\'", "'").replace('\\t', ' ').replace('\\\\', '\\')


def literals(expr):
    return unescape("".join(re.findall(STR, expr)))


def field(block, name):
    m = re.search(r'def->' + name + r'\s*=\s*(.*?);\s*(?://.*)?\n', block, re.S)
    return m.group(1) if m else None


def options():
    src = (REF / "src/libslic3r/PrintConfig.cpp").read_text()
    enum_names = {}
    for m in re.finditer(r'(?:s_keys_map_(\w+)|t_config_enum_values\s+(\w+))\s*(?:=\s*)?\{(.*?)\n\s*\};', src, re.S):
        for key, ident in re.findall(r'\{\s*"([^"]+)"\s*,\s*(?:int\()?([\w:]+)', m.group(3)):
            enum_names[ident.split("::")[-1]] = key
    result = {}
    parts = re.split(r'this->add(?:_nullable)?\(\s*"', src)
    for part in parts[1:]:
        m = re.match(r'(\w+)"\s*,\s*(co\w+)', part)
        if not m:
            continue
        key, kind = m.groups()
        block = part[:6000]
        o = {"type": kind[2:]}
        for ours, theirs in (("label", "label"), ("full", "full_label"), ("tip", "tooltip"), ("unit", "sidetext"),
                             ("category", "category")):
            v = field(block, theirs)
            if v and '"' in v and literals(v):
                o[ours] = literals(v)
        if "unit" in o:
            o["unit"] = {"ssecond": "s", "money/kg": "/kg", "money/h": "/h"}.get(o["unit"], o["unit"])
        for name in ("min", "max"):
            v = field(block, name)
            if v:
                try:
                    o[name] = float(v.rstrip("f"))
                except ValueError:
                    pass
        mode = field(block, "mode")
        o["mode"] = {"comSimple": 0, "comAdvanced": 1}.get(mode, 2 if mode else 0)
        if re.search(r'def->readonly\s*=\s*true', block):
            o["readonly"] = True
        if re.search(r'def->multiline\s*=\s*true|is_code\s*=\s*true', block):
            o["code"] = True
        values = re.findall(r'enum_values\.(?:push_back|emplace_back)\(\s*"([^"]*)"', block)
        labels = [unescape(x) for x in re.findall(r'enum_labels\.(?:push_back|emplace_back)\(\s*(?:L\(|u8L\()?\s*"([^"]*)"', block)]
        if not values:
            m = re.search(r'enum_values\s*=\s*\{(.*?)\}', block, re.S)
            values = re.findall(r'"([^"]*)"', m.group(1)) if m else []
            m = re.search(r'enum_labels\s*=\s*\{(.*?)\};', block, re.S)
            labels = re.findall(r'"([^"]*)"', m.group(1)) if m else []
        # def->enum_values = def_top_fill_pattern->enum_values
        shared = re.search(r'enum_values\s*=\s*(\w+)->enum_values', block)
        source = re.search(shared.group(1) + r'\s*=\s*def\s*=\s*this->add\("(\w+)"', src) if shared else None
        if source and "enum" in result.get(source.group(1), {}):
            values, labels = zip(*result[source.group(1)]["enum"])
        if values and kind in ("coEnum", "coEnums"):
            o["enum"] = [[v, labels[i] if i < len(labels) else v] for i, v in enumerate(values)]
        m = re.search(r'set_default_value\(\s*new\s+\w+(?:<[^>]*>)?\s*[({](.*?)[)}]\s*\)\s*;', block, re.S)
        if m:
            raw = m.group(1).strip().strip("{}() ")
            if "Point" in block[m.start():m.end()] or kind in ("coPoint", "coPoints"):
                d = raw.replace("Vec2d(", "")
            elif kind in ("coString", "coStrings"):
                d = literals(raw)
            else:
                first = raw.split(",")[0].strip()
                if kind in ("coEnum", "coEnums"):
                    d = enum_names.get(re.sub(r'.*::', '', first).strip("() "), "")
                    if not d and values:
                        d = values[0]
                elif kind in ("coBool", "coBools"):
                    d = "1" if first in ("true", "1") else "0"
                elif kind.startswith("coFloatOrPercent") or kind.startswith("coFloatsOrPercents"):
                    d = first.rstrip(".") + ("%" if "true" in raw else "")
                elif kind.startswith("coPercent"):
                    d = first.rstrip(".") + "%"
                else:
                    d = {"INITIAL_LAYER_HEIGHT": "0.2"}.get(first, first.rstrip("f"))
            d = re.sub(r'^FloatOrPercent\(', '', d).replace("INITIAL_RAFT_LAYERS", "0")
            o["default"] = d[:-1] if d.endswith(".") else d
        else:
            o["default"] = ""
        result.setdefault(key, o)
    return result


def layout(opts):
    src = (REF / "src/slic3r/GUI/Tab.cpp").read_text()
    pages = {"print": [], "filament": [], "printer": []}
    owner = None
    group = None
    seen = set()
    for line in src.splitlines():
        m = re.match(r'(?:\w[\w:<>\s\*&]*\s)?(Tab\w*)::(\w+)\(', line)
        if m:
            cls, fn = m.groups()
            owner = {"TabPrint": "print", "TabFilament": "filament", "TabPrinter": "printer"}.get(cls)
            if not re.match(r'build|add_', fn):
                owner = None
            group = None
        if owner is None or line.strip().startswith("//"):
            continue
        m = re.search(r'add_options_page\((?:L|_L)?\(?"([^"]+)"', line)
        if m:
            title = m.group(1)
            page = next((p for p in pages[owner] if p["title"] == title), None)
            if not page:
                page = {"title": title, "groups": []}
                pages[owner].append(page)
            pages[owner].remove(page)
            pages[owner].append(page)
            group = None
        m = re.search(r'new_optgroup\((?:L|_L)?\(?"([^"]*)"', line)
        if m and pages[owner]:
            group = {"title": m.group(1), "options": []}
            pages[owner][-1]["groups"].append(group)
        if group is not None:
            for key in re.findall(r'(?:append_single_option_line|get_option|append_option_line)\((?:optgroup,\s*)?"(\w+)"', line):
                if key in opts and (owner, key) not in seen and opts[key].get("label"):
                    seen.add((owner, key))
                    group["options"].append(key)
    generated_groups(opts, pages)
    for owner in pages:
        for p in pages[owner]:
            p["groups"] = [g for g in p["groups"] if g["options"]]
        pages[owner] = [p for p in pages[owner] if p["groups"]]
    return pages


RETRACTION = ["retraction_length", "retract_restart_extra", "z_hop", "z_hop_types", "retraction_speed",
              "deretraction_speed", "retraction_minimum_travel", "retract_when_changing_layer", "wipe", "wipe_distance",
              "retract_before_wipe"]


def generated_groups(opts, pages):
    """Groups the reference builds in loops, which the line scanner cannot see."""
    def page(owner, title):
        return next(p for p in pages[owner] if p["title"] == title)

    axes = [("x", "500", "1500", "10"), ("y", "500", "1500", "10"), ("z", "12", "500", "0.4"), ("e", "120", "5000", "2.5")]
    limits = {"Speed limitation": [], "Acceleration limitation": [], "Jerk limitation": []}
    for axis, *defaults in axes:
        for (title, stem, noun, unit), default in zip(
                (("Speed limitation", "speed", "speed", "mm/s"), ("Acceleration limitation", "acceleration", "acceleration", "mm/s²"),
                 ("Jerk limitation", "jerk", "jerk", "mm/s")), defaults):
            key = f"machine_max_{stem}_{axis}"
            opts[key] = {"type": "Floats", "label": f"Maximum {noun} {axis.upper()}", "unit": unit, "min": 0.0, "mode": 0,
                         "tip": f"Maximum {noun} of the {axis.upper()} axis.", "default": default}
            limits[title].append(key)
    limits["Acceleration limitation"] += [f"machine_max_acceleration_{k}" for k in ("extruding", "retracting", "travel")]
    page("printer", "Motion ability")["groups"] += [{"title": t, "options": k} for t, k in limits.items()]
    keys = [k for k in RETRACTION if k in opts]
    page("printer", "Extruder")["groups"].append({"title": "Retraction", "options": keys})
    for k in keys:
        opts[f"filament_{k}"] = {**opts[k], "label": opts[k].get("label", k)}
    pages["filament"].insert(2, {"title": "Setting Overrides", "groups": [
        {"title": "Retraction", "options": [f"filament_{k}" for k in keys]}]})


def resolve(folder, name, cache):
    if name in cache:
        return cache[name]
    hits = index.get((folder, name))
    if not hits:
        return {}
    data = json.loads(hits.read_text())
    base = dict(resolve(folder, data["inherits"], cache)) if data.get("inherits") else {}
    base.update(data)
    cache[name] = base
    return base


index = {}


def machines():
    vendors = []
    for vendor_file in sorted((REF / "resources/profiles").glob("*.json")):
        folder = vendor_file.with_suffix("")
        if not (folder / "machine").is_dir() or vendor_file.stem in ("OrcaFilamentLibrary", "Custom"):
            continue
        for p in folder.glob("machine/**/*.json"):
            index.setdefault((folder, p.stem), p)
        cache, models = {}, {}
        for (f, stem), p in list(index.items()):
            if f != folder:
                continue
            m = resolve(folder, stem, cache)
            model = m.get("printer_model")
            if m.get("type") != "machine" or m.get("instantiation") != "true" or not model:
                continue
            area = m.get("printable_area") or []
            pts = [tuple(float(v) for v in a.split("x")) for a in area if re.fullmatch(r"[-\d.]+x[-\d.]+", a)]
            if not pts:
                continue
            size = [max(p[i] for p in pts) - min(p[i] for p in pts) for i in (0, 1)]
            height = m.get("printable_height", "0")
            entry = models.setdefault(model, {"name": model, "bed": [*size, float(height if isinstance(height, str) else height[0])],
                                              "round": len(pts) > 12, "nozzles": []})
            nozzle = m.get("nozzle_diameter", ["0.4"])
            nozzle = nozzle[0] if isinstance(nozzle, list) else nozzle
            if nozzle not in entry["nozzles"]:
                entry["nozzles"].append(nozzle)
        if models:
            info = json.loads(vendor_file.read_text())
            for m in models.values():
                m["nozzles"].sort(key=float)
            vendors.append({"name": info.get("name", folder.name), "models": sorted(models.values(), key=lambda m: m["name"])})
    return vendors


def qualities(opts):
    folder = REF / "resources/profiles/BBL"
    for p in folder.glob("process/**/*.json"):
        index.setdefault((folder, p.stem), p)
    out, cache = [], {}
    for p in sorted(folder.glob("process/*@BBL X1C.json")):
        r = resolve(folder, p.stem, cache)
        if r.get("instantiation") != "true":
            continue
        values = {}
        for k, v in r.items():
            if k in opts and k not in ("compatible_printers", "inherits"):
                v = v[0] if isinstance(v, list) and v else v
                if opts[k]["type"].startswith("Percent") and isinstance(v, str) and not v.endswith("%"):
                    v += "%"
                if isinstance(v, str) and v != opts[k]["default"]:
                    values[k] = v
        out.append({"name": p.stem.split(" @")[0], "about": r.get("description", ""), "values": values})
    return out


opts = options()
pages = layout(opts)
for config in ("PrintObjectConfig", "PrintRegionConfig"):
    header = (REF / "src/libslic3r/PrintConfig.hpp").read_text()
    body = re.search(r'PRINT_CONFIG_CLASS_DEFINE\(\s*' + config + r',(.*?)\n\)', header, re.S).group(1)
    for key in re.findall(r'\(\(\w+,\s*(\w+)', body):
        if key in opts:
            opts[key]["object"] = True
used = {k for ps in pages.values() for p in ps for g in p["groups"] for k in g["options"]}
OUT.mkdir(exist_ok=True)
dump = lambda name, data: (OUT / name).write_text(json.dumps(data, ensure_ascii=False, separators=(",", ":")) + "\n")
dump("settings.json", {"options": {k: v for k, v in opts.items() if k in used}, "pages": pages})
dump("machines.json", {"vendors": machines(), "qualities": qualities(opts)})
print({o: sum(len(g["options"]) for p in ps for g in p["groups"]) for o, ps in pages.items()}, len(used), "of", len(opts))
