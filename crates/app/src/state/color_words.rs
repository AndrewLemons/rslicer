//! Colors in words, for telling two of them apart.

use rslicer_config::color::Lab;

const WORDS: [([u8; 3], &str); 23] = [
    ([20, 20, 20], "black"),
    ([70, 72, 75], "dark gray"),
    ([140, 140, 140], "gray"),
    ([205, 205, 205], "light gray"),
    ([250, 250, 250], "white"),
    ([232, 219, 190], "beige"),
    ([120, 75, 45], "brown"),
    ([200, 35, 35], "red"),
    ([120, 20, 30], "dark red"),
    ([235, 120, 95], "coral"),
    ([240, 130, 30], "orange"),
    ([245, 205, 40], "yellow"),
    ([150, 200, 60], "lime"),
    ([40, 150, 70], "green"),
    ([20, 80, 45], "dark green"),
    ([40, 175, 170], "turquoise"),
    ([120, 185, 235], "light blue"),
    ([35, 95, 200], "blue"),
    ([15, 45, 190], "blue"),
    ([25, 40, 95], "dark blue"),
    ([120, 60, 170], "purple"),
    ([235, 130, 185], "pink"),
    ([205, 40, 130], "magenta"),
];

pub fn color_name(color: [u8; 3]) -> &'static str {
    let wanted = Lab::new(color);
    let near = |known: &[u8; 3]| Lab::new(*known).distance(&wanted);
    let nearest = WORDS.iter().min_by(|(a, _), (b, _)| near(a).total_cmp(&near(b)));
    nearest.map_or("another color", |(_, name)| name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_are_called_what_people_call_them() {
        let names = [[255, 255, 255], [0, 0, 0], [0, 174, 66], [240, 220, 180], [10, 45, 180], [247, 89, 60]];
        let names = names.map(color_name);
        assert_eq!(names[..5], ["white", "black", "green", "beige", "blue"]);
        assert!(["coral", "orange", "red"].contains(&names[5]));
    }
}
