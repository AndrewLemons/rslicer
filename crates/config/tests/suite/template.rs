//! Orca: tests/libslic3r/test_placeholder_parser.cpp

use rslicer_config::{Condition, DynamicConfig, Env, OptionId, Session, Template, Variables, Vars};

fn config(entries: &[(&str, &str)]) -> DynamicConfig {
    let mut config = DynamicConfig::defaults();
    for (key, value) in entries {
        config.set_orca_text(OptionId::from_orca_name(key).unwrap(), value).unwrap();
    }
    config
}

struct Setup {
    config: DynamicConfig,
    vars: Variables,
    session: Session,
    check_all: bool,
}

impl Setup {
    fn new(entries: &[(&str, &str)]) -> Self {
        Self {
            config: config(entries),
            vars: Variables::new(),
            session: Session::default(),
            check_all: false,
        }
    }

    fn render(&mut self, template: &str) -> Result<String, String> {
        let template = Template::parse(template).map_err(|e| e.to_string())?;
        let vars: &[&dyn Vars] = &[&self.vars, &self.config];
        let session = Some(&mut self.session);
        template
            .render(Env { vars, session, check_all_branches: self.check_all, ..Env::default() })
            .map_err(|e| e.to_string())
    }

    #[track_caller]
    fn check(&mut self, template: &str, expected: &str) {
        assert_eq!(self.render(template).as_deref(), Ok(expected), "{template}");
    }

    #[track_caller]
    fn fails(&mut self, template: &str, message: &str) {
        let error = self.render(template).expect_err(template);
        assert!(error.contains(message), "{template}: {error}");
    }
}

fn scripting() -> Setup {
    let mut setup = Setup::new(&[
        ("printer_notes", "  PRINTER_VENDOR_PRUSA3D  PRINTER_MODEL_MK2  "),
        ("nozzle_diameter", "0.6,0.6,0.6,0.6"),
        ("nozzle_temperature", "357,359,363,378"),
        ("inner_wall_line_width", "150%"),
        ("scarf_joint_speed", "50%"),
    ]);
    setup.vars.set("foo", 0);
    setup.vars.set("bar", 2);
    setup.vars.set("num_extruders", 4);
    setup
}

#[test]
fn text_and_variables() {
    let mut s = scripting();
    s.check("[nozzle_temperature[foo]]", "357");
    s.check("[nozzle_temperature_2]", "363");
    s.check("[nozzle_temperature_[bar]]", "363");
    s.check("{nozzle_temperature[foo]}", "357");
    s.check("test [ nozzle_temperature [foo] ] \n hu", "test 357 \n hu");
    s.check("a}b]c", "a}b]c");
    s.check(" \n G28 \n", "G28 \n");
    s.check("Käse {\"größer\"} 🧀", "Käse größer 🧀");
    s.check(r#"{"a\nb\"c\\"}"#, "a\nb\"c\\");
    s.fails(r#"{"a\t"}"#, "Invalid escape sequence");
    s.fails("[no_such_thing]", "Variable does not exist");
    s.fails("{no_such_thing}", "Not a variable name");
    s.fails("{ä}", "Non-ASCII7 characters");
    s.fails("{nozzle_temperature}", "Referencing a vector variable when scalar is expected");
}

#[test]
fn arithmetic() {
    let mut s = scripting();
    for (template, expected) in [
        ("{2*3}", "6"),
        ("{2*3/6}", "1"),
        ("{2*3/12}", "0"),
        ("{2.*3/12}", "0.5"),
        ("{10%2.5}", "0"),
        ("{11%2.5}", "1"),
        ("{2*(3-12)}", "-18"),
        ("{2*foo*(3-12)}", "0"),
        ("{2*bar*(3-12)}", "-36"),
        ("{2.5*bar*(3-12)}", "-45"),
        ("{min(12, 14)}", "12"),
        ("{max(12, 14)}", "14"),
        ("{min(13.4, -1238.1)}", "-1238.1"),
        ("{max(13.4, -1238.1)}", "13.4"),
        ("{int(13.4)}", "13"),
        ("{int(-13.4)}", "-13"),
        ("{round(13.4)}", "13"),
        ("{round(-13.4)}", "-13"),
        ("{round(13.6)}", "14"),
        ("{round(-13.6)}", "-14"),
        ("{round(13.5)}", "14"),
        ("{floor(13.9)}", "13"),
        ("{floor(-13.1)}", "-14"),
        ("{ceil(13.1)}", "14"),
        ("{ceil(-13.9)}", "-13"),
        ("{digits(5, 15)}", "              5"),
        ("{digits(5., 15)}", "              5"),
        ("{zdigits(5, 15)}", "000000000000005"),
        ("{zdigits(5., 15)}", "000000000000005"),
        ("{digits(5, 15, 8)}", "     5.00000000"),
        ("{zdigits(5, 15, 8)}", "000005.00000000"),
        ("{digits(13.84375892476, 15, 8)}", "    13.84375892"),
        ("{zdigits(13.84375892476, 15, 8)}", "000013.84375892"),
        ("{zdigits(-3, 5)}", "-0003"),
        ("{zdigits(2.5, 2)}{zdigits(2.5, 2, 0)}", "0302"),
        ("{interpolate_table(13.5, (0, 0), (20, 20))}", "13.5"),
        ("{interpolate_table(13, (0, 0), (20, 20), (30, 20))}", "13"),
        ("{interpolate_table(25, (0, 0), (20, 20), (30, 20))}", "20"),
        ("{1e3 + .5}", "1000.5"),
        ("{-2 + +3}", "1"),
        ("{1234567.5}", "1234567.5"),
        ("{0.00001}", "0.00001"),
        ("{2147483647 + 1}", "-2147483648"),
    ] {
        s.check(template, expected);
    }
    s.fails("{sqrt(16)}", "Expecting `;` or `}`");
    s.fails("{1/0}", "Division by zero");
    s.fails("{1%0.}", "Division by zero");
    s.fails("{1 + true}", "Cannot add non-numeric types");
    s.fails("{99999999999}", "too large");
    s.fails("{interpolate_table(31, (0, 0), (20, 20), (30, 20))}", "outside the table range");
    s.fails("{interpolate_table(3, (10, 0), (2, 20))}", "must be increasing");
}

#[test]
fn regular_expressions() {
    let mut s = scripting();
    s.check(r#"{regex_replace("part.stl", /\.[^.]*$/, "")}"#, "part");
    s.check(r#"{regex_replace("Bracket v2.1", /\.stl$/, "")}"#, "Bracket v2.1");
    s.check(r#"{regex_replace("a-b-c", /-/, "_")}"#, "a_b_c");
    s.check(r#"{regex_replace("a b", / */, "_")}"#, "_a__b_");
    s.check(r#"{regex_replace("v12", /v(\d+)/, "$1")}"#, "12");
    s.check(r#"{regex_replace("v12", /v(\d+)/, "<$&|${1}mm|$$>")}"#, "<v12|12mm|$>");
    s.check(r#"{regex_replace("part.stl", /\.[^.]*$/, "") + ".gcode"}"#, "part.gcode");
    s.fails(r#"{regex_replace("x", /[/, "")}"#, "Regular expression compilation failed");
    s.fails(r#"{regex_replace(123, /2/, "")}"#, "first parameter must be a string");
    s.check(r#"{if false}{regex_replace("x", /[/, "y")}{endif}done"#, "done");
    s.check(r#"{one_of("PLA", "ABS", /P.A/)}"#, "true");
    s.check(r#"{one_of("PLA", "ABS", ~"PL" + "B")}"#, "false");
    s.check(r#"{one_of("PLA", "ABS", ~("PL" + "."),)}"#, "true");
    // Notes have several lines.
    s.vars.set("notes", "first\nPRINTER_MODEL_X\nlast");
    s.check("{notes =~ /.*PRINTER_MODEL_X.*/}", "true");
    s.check("{notes !~ /.*PRINTER_MODEL_Y.*/}", "true");
    s.check(r"{notes =~ /(?!second).*last/}", "true");
    s.fails("{1 =~ /1/}", "must be a string");
}

#[test]
fn percentages() {
    let mut s = scripting();
    s.check("{line_width}", "0.675");
    s.check("{min_width_top_surface}", "2.7");
    s.check("{infill_anchor}", "2.7");
    s.fails("{scarf_joint_speed}", "ratio_over");

    let mut s = Setup::new(&[
        ("outer_wall_speed", "60,70,80,90"),
        ("small_perimeter_speed", "50%,80%,0,50%"),
        ("nozzle_diameter", "0.4,0.4,0.4,0.4"),
        ("pressure_advance", "1.5,2,3,4"),
    ]);
    for (i, name) in ["foo", "bar", "", "baz"].iter().enumerate() {
        s.vars.set(name, i as i32);
    }
    for (template, expected) in [
        ("{small_perimeter_speed[0]}", "30"),
        ("{small_perimeter_speed[1]}", "56"),
        ("{small_perimeter_speed[2]}", "0"),
        ("{small_perimeter_speed[3]}", "45"),
        ("{small_perimeter_speed[bar]}", "56"),
        ("{small_perimeter_speed[baz]}", "45"),
        ("{small_perimeter_speed[99]}", "30"),
        ("{small_perimeter_speed}", "30"),
        ("{outer_wall_speed}", "60"),
        ("{outer_wall_speed[2]}", "80"),
        ("{pressure_advance}", "1.5"),
        ("{pressure_advance[2]}", "3"),
    ] {
        s.check(template, expected);
    }
}

#[test]
fn conditions() {
    let s = scripting();
    for (condition, expected) in [
        ("12 == 12", true),
        ("12 != 12", false),
        ("12 <> 12", false),
        (r#""has some PATTERN embedded" =~ /.*PATTERN.*/"#, true),
        (r#""has some PATTERN embedded" =~ /.*PTRN.*/"#, false),
        ("foo + 2 == bar", true),
        ("foo + 3 == bar", false),
        ("(12 == 12) and (13 != 14)", true),
        ("(12 == 12) && (13 != 14)", true),
        ("(12 == 12) or (13 == 14)", true),
        ("(12 == 12) || (13 == 14)", true),
        ("(12 == 12) and not (13 == 14)", true),
        ("(12 == 12) ? (1 - 1 == 0) : (2 * 2 == 3)", true),
        ("(12 == 21/2) ? (1 - 1 == 0) : (2 * 2 == 3)", false),
        ("(12 == 13) ? (1 - 1 == 3) : (2 * 2 == 4)", true),
        ("(12 == 2 * 6) ? (1 - 1 == 3) : (2 * 2 == 4)", false),
        ("12 < 3", false),
        ("12 < 22", true),
        ("12 > 3", true),
        ("12 > 22", false),
        ("12 <= 3", false),
        ("12 <= 12", true),
        ("12 >= 22", false),
        ("12 >= 12", true),
        (
            "printer_notes=~/.*PRINTER_VENDOR_PRUSA3D.*/ and printer_notes=~/.*PRINTER_MODEL_MK2.*/ \
             and nozzle_diameter[0]==0.6 and num_extruders>1",
            true,
        ),
        ("printer_notes=~/.*PRINTertER_MODEL_MK2.*/ or (nozzle_diameter[0]==0.6 and num_extruders>1)", true),
        ("printer_notes=~/.*PRINTertER_MODEL_MK2.*/ or (nozzle_diameter[0]==0.3 and num_extruders>1)", false),
        ("false ? no_such_var == 1 : true", true),
    ] {
        let result = Condition::parse(condition).and_then(|c| c.evaluate(&[&s.vars, &s.config]));
        assert_eq!(result, Ok(expected), "{condition}");
    }
    assert!(Condition::parse("12").unwrap().evaluate(&[]).is_err());
    assert!(Condition::parse("1 == 1 {").is_err());
}

#[test]
fn local_and_global_variables() {
    let source = [("filament_notes", "testnotes"), ("nozzle_temperature", "357,359,363,378")];
    for scope in ["local", "global"] {
        for (body, expected) in [
            ("{@ v = 33+2}{v}", "35"),
            (r#"{@ v = "mine" + "only" + "mine"}{v}"#, "mineonlymine"),
            (r#"{@ v = "part.stl"}{regex_replace(v, /\.[^.]*$/, "")}"#, "part"),
            ("{@ v = 1 + 1 == 2}{v}", "true"),
            ("{@ v = 33+2}{v = 12}{v}", "12"),
            (r#"{@ v = "mine"}{v = "yours"}{v}"#, "yours"),
            ("{@ v = true}{v = false}{v}", "false"),
            ("{@ v = 33+2}{@ v = 12}{v}", "12"),
            (r#"{@ v = "mine"}{@ v = "yours"}{v}"#, "yours"),
            ("{@ v = 1}{v = 2.7}{v}", "2"),
            ("{@ v = (1 + 2) * 3}{v}", "9"),
            ("{@ v = repeat(2*3, 4*6)}{v[5]}", "24"),
            (r#"{@ v = repeat(2*3, "mine" + "only")}{v[5]}"#, "mineonly"),
            ("{@ v = repeat(5, 1 + 1 == 2)}{v[4]}", "true"),
            ("{@ v = (2*3, 4*6, 5*5)}{v[1]}", "24"),
            ("{@ v = (2*3, 4.5)}{v[0]}/{v[1]}", "6/4.5"),
            (r#"{@ v = (2*3, "mine", 8)}{v[1]}{v[2]}"#, "mine8"),
            ("{@ v = (3*3 == 8, 1 + 1 == 2)}{v[1]}", "true"),
            ("{@ v = (1, 2, 3)}{v[1] = 7}{v[0]}{v[1]}{v[2]}", "173"),
            ("{@ v = nozzle_temperature}{v[0]}", "357"),
            ("{@ v = filament_notes}{v[0]}", "testnotes"),
            ("{@ v = nozzle_temperature}{v = repeat(2*3, 4*6)}{v[5]}", "24"),
            ("{@ v = nozzle_temperature}{v = (2*3, 4*6)}{v[1]}", "24"),
            ("{@ v = nozzle_temperature}{v = (1)}{v = nozzle_temperature}{v[0]}", "357"),
            (r#"{@ v = filament_notes}{v = (2*3, "mine")}{v = filament_notes}{v[0]}"#, "testnotes"),
            ("{@ v = (0, 1, 2, 3)}{size(v)}{empty(v)}", "4false"),
            ("{@ v = (0);v=();size(v);empty(v)}", "0true"),
        ] {
            Setup::new(&source).check(&body.replace('@', scope), expected);
        }
    }

    let mut s = Setup::new(&source);
    s.check("{global count = 1}", "");
    s.check("{count = count + 1}{count}", "2");
    s.check("{count}", "2");
    s.fails("{local count = 1}", "already defined in global scope");
    s.fails("{local layer_height = 1}", "already defined in read-only");
    s.fails("{layer_height = 1}", "Cannot modify a read-only variable");
    s.fails("{local a = (1, 2)}{a = 1}", "Cannot assign a scalar value to a vector variable");
    s.fails("{local a = 1}{a = (1, 2)}", "Cannot assign a vector value to a scalar variable");
    s.fails("{local a = (1, 2)}{a[2] = 1}", "Index out of range");
    s.fails("{local a = (1, true)}", "Mixing numeric and boolean");
    s.fails("{local a = ()}", "empty initializer list");
    s.fails("{local a = repeat(-1, 2)}", "Negative number of elements");
}

#[test]
fn nested_branches() {
    let mut s = Setup::new(&[]);
    for (template, expected) in [
        (
            "{if 1 == 1}{local myints = (5, 4, 3, 2, 1)}{else}{local myfloats = (1., 2.)}{endif}\
             {myints[1]},{size(myints)}",
            "4,5",
        ),
        ("{if 1 == 0}{local a = (5, 4)}{else}{local b = (1., 2., 3.)}{endif}{size(b)}", "3"),
        ("{if 1 == 0 then local a = (5, 4);else;local b = (1., 2., 3.);endif}{size(b)}", "3"),
        (
            "{if 1 == 1}{if 2 == 3}{nejaka / haluz}{else}{local myints = (6, 5, 4, 3, 2, 1)}{endif}{else}\
             {if zase * haluz}{else}{local myfloats = (1., 2., 3.)}{endif}{endif}{size(myints)}",
            "6",
        ),
        ("{if false then else;local a = (1., 2., 3.);endif}{size(a)}", "3"),
        (
            "{if 1 == 1 then if 2 == 3}nejaka / haluz{else local myints = (6, 5, 4, 3, 2, 1) endif \
             else if zase * haluz then else local myfloats = (1., 2.) endif endif}{size(myints)}",
            "6",
        ),
        (
            "{if 1 == 1 then if 2 == 3 then nejaka / haluz else}{local myints = (6, 5, 4, 3, 2, 1)}{endif \
             else}{if zase * haluz}{else local myfloats = (1., 2.) endif}{endif}{size(myints)}",
            "6",
        ),
        ("{if false then elsif false then else endif}", ""),
        ("{if false}a{elsif true}b{elsif true}c{else}d{endif}", "b"),
        ("{if false}a{elsif false}b{else}d{endif}", "d"),
        ("{if true}\n  G1\n{endif}\nG2", "\n  G1\n\nG2"),
        ("{if false}{local a = layer_height + 1}{endif}ok", "ok"),
        ("{if false}{no_such_var}[no_such_var]{endif}ok", "ok"),
        ("{true ? 1 : no_such_var}", "1"),
    ] {
        s.check(template, expected);
    }
    s.fails("{if true}a", "{if}{else}{endif}");
    s.fails("{endif}", "{if}{else}{endif}");
    s.fails("{if 1}a{endif}", "Not a boolean expression");
    s.fails("{}", "Expecting an expression");
    s.fails("{1", "Expecting `;` or `}`");
}

#[test]
fn names_in_all_branches_can_be_checked() {
    let mut s = Setup::new(&[]);
    s.vars.set("idx", 0);
    s.check_all = true;
    s.fails("{if false}{no_such_var}{endif}", "Not a variable name (in an inactive branch)");
    s.fails("{if false}[no_such_var]{endif}", "Variable does not exist (in an inactive branch)");
    s.fails("{if false}[nozzle_temperature[no_such_var]]{endif}", "(in an inactive branch)");
    s.fails("{if true}{else}{no_such_var}{endif}", "(in an inactive branch)");
    s.fails("{if false}{local a = no_such_var + 1}{endif}", "(in an inactive branch)");
    s.check(
        "{if false}{layer_height}[layer_height][nozzle_temperature_0][nozzle_temperature[idx]]{endif}ok",
        "ok",
    );
    s.check("{if false}{local a = 1}{a = a + 1}{a}{endif}{if false}{a}{endif}ok", "ok");
    s.check("{if false}{global g = 1}{endif}{if false}{g}{endif}ok", "ok");
    s.check("{if false}{g}{endif}ok", "ok");
}

#[test]
fn deferred_values_can_only_be_printed() {
    let mut s = Setup::new(&[]);
    s.vars.set_deferred("total_weight", "@TOTAL_WEIGHT@");
    s.vars.set_deferred("used_filament", "@USED_FILAMENT_LENGTH@");
    s.vars.set("label", "W");
    for (template, expected) in [
        ("{total_weight}", "@TOTAL_WEIGHT@"),
        ("[total_weight]", "@TOTAL_WEIGHT@"),
        (r#"{label + ": " + total_weight + "g"}"#, "W: @TOTAL_WEIGHT@g"),
        (r#"{total_weight + "g, " + used_filament + "m"}"#, "@TOTAL_WEIGHT@g, @USED_FILAMENT_LENGTH@m"),
        (r#"{"W " + total_weight + "g for " + 3 + " parts"}"#, "W @TOTAL_WEIGHT@g for 3 parts"),
        ("{true ? total_weight : 0}", "@TOTAL_WEIGHT@"),
        (r#"{regex_replace("x", /x/, total_weight)}"#, "@TOTAL_WEIGHT@"),
        ("{local w = total_weight}{w}", "@TOTAL_WEIGHT@"),
        ("{if false}{total_weight * 2}{endif}ok", "ok"),
        ("{label + 1}", "W1"),
        (r#"{if label > "A"}yes{endif}"#, "yes"),
        (r#"{if regex_replace(label, /X/, total_weight) == "W"}yes{endif}"#, "yes"),
    ] {
        s.check(template, expected);
    }
    for template in [
        "{total_weight + 1}",
        "{1 + total_weight}",
        "{total_weight * 2}",
        "{-total_weight}",
        "{int(total_weight)}",
        "{min(total_weight, 5)}",
        "{digits(total_weight, 5)}",
        "{total_weight + used_filament}",
        "{if total_weight > 100}heavy{endif}",
        r#"{if total_weight == "1"}one{endif}"#,
        "{total_weight and true}",
        "{total_weight ? 1 : 0}",
        "{if total_weight =~ /1.*/}one{endif}",
        r#"{one_of(total_weight, "1")}"#,
        r#"{regex_replace(total_weight, /1/, "2")}"#,
        r#"{("W" + total_weight) == "W1"}"#,
        "{filament_change(total_weight)}",
        r#"{regex_replace("x", /x/, total_weight) * 2}"#,
        r#"{if regex_replace("x", /x/, "W" + total_weight) > "W1"}heavy{endif}"#,
        "{local w = total_weight}{w > 1}",
        r#"{global g = "W" + total_weight}{if g == "W1"}one{endif}"#,
    ] {
        s.fails(template, "known only after the G-code is generated");
    }
    s.fails(
        r#"{global v = (1, 2)}{global v = "W" + total_weight}"#,
        "Cannot assign a scalar value to a vector variable",
    );
}

#[test]
fn lists_without_an_index_follow_the_filament() {
    let render = |map: &str, filament, template: &str| {
        let mut settings = DynamicConfig::new();
        for (key, value) in [("filament_map", map), ("z_hop", "0.4,3"), ("nozzle_diameter", "0.4,0.6")] {
            settings.set_orca_text(OptionId::from_orca_name(key).unwrap(), value).unwrap();
        }
        let env = Env { vars: &[&settings], filament, ..Env::default() };
        Template::parse(template).unwrap().render(env).unwrap()
    };
    assert_eq!(render("1,1", 0, "{z_hop}"), "0.4");
    assert_eq!(render("1,1", 1, "{z_hop}"), "3");
    assert_eq!(render("1,1", 1, "{nozzle_diameter}"), "0.4");
    assert_eq!(render("1,2", 1, "{nozzle_diameter}"), "0.6");
    assert_eq!(render("1,2", 0, "{filament_change(1)}{z_hop}"), "3");
}

#[test]
fn outputs_are_written_back() {
    let mut outputs = Variables::new();
    outputs.set("position", vec![1.0, 2.0]);
    outputs.set("extruded", 1.5);
    let template = Template::parse("{position[0] = position[0] + 0.5}{extruded = 3}").unwrap();
    template.render(Env { outputs: Some(&mut outputs), ..Env::default() }).unwrap();
    assert_eq!(outputs.get("position"), Some(&vec![1.5, 2.0].into()));
    assert_eq!(outputs.get("extruded"), Some(&3.0.into()));
}

#[test]
fn random_numbers_repeat_with_the_seed() {
    let template = Template::parse("{random(1, 6)} {random(0., 1.)}").unwrap();
    let render = |seed| {
        let mut session = Session::new(seed);
        template.render(Env { session: Some(&mut session), ..Env::default() }).unwrap()
    };
    assert_eq!(render(1), render(1));
    assert_ne!(render(1), render(2));
    let dice: Vec<i32> =
        (0..100).map(|seed| render(seed).split(' ').next().unwrap().parse().unwrap()).collect();
    assert_eq!((dice.iter().min(), dice.iter().max()), (Some(&1), Some(&6)));
    assert!(template.render(Env::default()).is_err());
}

#[test]
fn errors_point_at_the_problem() {
    let error = Template::parse("G28\n  ä {1 + }\nG1").unwrap_err();
    assert_eq!((error.line, error.column), (2, 9));
    assert_eq!(
        error.to_string(),
        "Parsing error at line 2: Expecting an expression.\n  ä {1 + }\n         ^\n"
    );
}

#[test]
fn hostile_templates_do_not_overflow_the_stack() {
    for template in [
        format!("{{{}1{}}}", "(".repeat(100_000), ")".repeat(100_000)),
        format!("{{{}1}}", "-".repeat(100_000)),
        format!("{{1{}}}", "+1".repeat(100_000)),
        "{if true}".repeat(100_000),
        format!("{{a{}", "[a".repeat(100_000)),
    ] {
        assert!(Template::parse(&template).is_err());
    }
}

#[test]
fn hostile_templates_do_not_fill_the_memory() {
    let start = format!("local s = \"{}\"; ", "x".repeat(64));
    let double = "s = s + s; ".repeat(60);
    let long = format!("{start}{}", "s = s + s; ".repeat(11));
    for template in [
        format!("{{{start}{double}if false}}{{s}}{{endif}}"),
        format!("{{{start}{double}}}"),
        format!("{{{long}}}{}", "{s}".repeat(1_000)),
        format!("{{{long}local l = repeat(100000, \"\"); l = repeat(100000, s)}}"),
        format!("{{{long}s = regex_replace(s, /x/, \"$&$&$&$&$&$&$&$&\")}}"),
        format!("{{{start}{}}}", "s = regex_replace(s, /.*/, \"$0$0$0$0$0$0$0$0$0$0$0$0\"); ".repeat(20)),
        format!("{{local l = repeat(1000000, 1); {}}}", "l[0] = 1; ".repeat(1_000)),
        format!("{{{}}}", "one_of(\"a\", ~\"(x{100}){99}\"); ".repeat(10_000)),
        format!("{{{}}}", "\"a\" =~ /(x{100}){99}/; ".repeat(10_000)),
    ] {
        let started = std::time::Instant::now();
        let mut setup = scripting();
        let error = setup.render(&template).expect_err("refused");
        assert!(["too much text", "too long", "too complex"].iter().any(|m| error.contains(m)), "{error}");
        assert!(started.elapsed().as_secs() < 20);
    }
}

#[test]
fn templates_of_a_print_share_a_limit() {
    let mut setup = scripting();
    setup.check("{global s = \"0123456789abcdef\"}", "");
    setup.render(&format!("{{{}}}", "s = s + s; ".repeat(16))).unwrap();
    let mut layers = 0;
    while setup.render("{s}{s}").is_ok() {
        layers += 1;
        assert!(layers < 10_000);
    }
    assert!(layers > 100);
}

#[test]
fn ordinary_replacements_fit_the_limit() {
    let mut setup = scripting();
    setup.vars.set("gcode", "G1 X10.5 Y20.25 E0.1\n".repeat(5_000));
    let text = setup.render("{regex_replace(gcode, /E/, \"F\")}").unwrap();
    assert_eq!(text.matches('F').count(), 5_000);
}

#[test]
fn settings_have_our_name_and_that_of_orca() {
    let mut setup = Setup::new(&[
        ("retraction_length", "0.8,1.2"),
        ("nozzle_temperature", "210,220"),
        ("layer_height", "0.25"),
        ("curr_bed_type", "Textured PEI Plate"),
        ("nozzle_type", "hardened_steel,brass"),
        ("z_hop_types", "Auto Lift,Spiral Lift"),
        ("inner_wall_line_width", "150%"),
        ("nozzle_diameter", "0.4,0.4"),
    ]);
    setup.vars.set("tool", 1);
    for (template, expected) in [
        ("{retraction.length[1]} {retraction_length[1]}", "1.2 1.2"),
        ("{retraction.length[tool] * 2}", "2.4"),
        ("{ retraction.length [ 0 ] }", "0.8"),
        ("[layer.height] [layer_height] {layer.height}", "0.25 0.25 0.25"),
        ("[temperature.nozzle_1] [temperature.nozzle[tool]] [nozzle_temperature_1]", "220 220 220"),
        ("{line_width.inner_wall}", "0.6"),
        ("{if layer.height>.2}a{elsif layer.height<.1}b{endif}", "a"),
        ("{size(retraction.length)} {is_nil(retraction.length[0])}", "2 false"),
        ("{filament_change.manual} {filament_change(0)}{if true and.5 < 1}!{endif}", "false !"),
        // A choice is spelled like the setting.
        ("{bed.type} {curr_bed_type} [bed.type]", "textured_pei Textured PEI Plate textured_pei"),
        ("{if bed.type == \"textured_pei\" and curr_bed_type == \"Textured PEI Plate\"}yes{endif}", "yes"),
        ("{nozzle.material[1]} [nozzle.material_0]", "brass hardened_steel"),
        ("{z_hop_types[1]} [z_hop_types_1]", "3 Spiral Lift"),
    ] {
        setup.check(template, expected);
    }
    // The slicer sets variables in place of some options, under the names it always used.
    setup.vars.set("layer_height", 0.1);
    setup.check("{layer.height}", "0.1");

    assert!(Condition::parse("nozzle.diameter[0]==0.4").unwrap().evaluate(&[&setup.config]).unwrap());
    setup.fails("{retraction.lenght[0]}", "Not a variable name");
    setup.fails("{retraction .length[0]}", "Expecting `;` or `}`");
    setup.fails("{local a.b = 1}", "have no dots");
    setup.fails("{layer.height = 1}", "Cannot modify a read-only variable");
}

#[test]
fn every_setting_can_be_named_in_a_template() {
    let config = DynamicConfig::defaults();
    for id in OptionId::all().filter(|id| id.is_setting() && id.def().overrides.is_none()) {
        let template =
            Template::parse(&format!("{{size({}) == size({})}}", id.name(), id.orca_name().unwrap()))
                .unwrap();
        let env = Env { vars: &[&config], ..Env::default() };
        let is_list = id.def().is_list;
        assert_eq!(template.render(env).is_ok(), is_list, "{id}: {}", id.name());
        assert!(Condition::parse(id.name()).is_ok(), "{}", id.name());
    }
}
