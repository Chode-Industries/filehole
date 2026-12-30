//! Daft names for everyone, so nobody has to use a real one, and what keeps names honest on screen. The same rules as web/names.js.
use unicode_normalization::UnicodeNormalization;
use unicode_properties::{GeneralCategory as Kind, GeneralCategoryGroup as Group, UnicodeGeneralCategory};

const FIRST: &str = "\
Soggy Unsupervised Reluctant Suspicious Wobbly Overcooked Dramatic Sleepy Invisible Accidental Crunchy Majestic Slippery Nocturnal Confused Turbo \
Gentle Feral Sideways Damp Glorious Untied Nervous Velvet Haunted Lopsided Caffeinated Forgetful Mysterious Inflatable Discount Emergency Squeaky \
Philosophical Borrowed Ominous Fluffy Unlicensed Electric Rusty Bashful Overdue Wandering Backwards Sparkly Grumpy Professional Amateur Secondhand \
Elusive Bouncy Pickled Cosmic Tactical Lukewarm Loud Whispering Triangular Buttered Undercover Jolly Misplaced Heroic Tangled Ambitious Snoozing \
Clockwork Fuzzy Theatrical Upholstered Portable Magnetic Untrained Bewildered Decorative Rogue Marinated Hypothetical Spare Waterproof Freelance \
Ceremonial Galloping Folding Unexpected Crinkly";
const SECOND: &str = "\
Lantern Moose Toast Badger Teapot Waffle Penguin Trombone Cactus Noodle Biscuit Otter Umbrella Pigeon Turnip Walrus Accordion Pickle Llama Doorknob \
Sausage Hedgehog Kettle Pancake Lobster Bagpipe Mango Goblin Sofa Potato Ferret Crumpet Yak Spatula Gherkin Platypus Bucket Dumpling Goose Wardrobe \
Radish Kazoo Beetle Muffin Wizard Stapler Ostrich Pretzel Narwhal Trousers Cabbage Raccoon Tuba Custard Lamp Hamster Gravy Lampshade Squid Parsnip \
Bathtub Alpaca Crouton Banjo Mitten Newt Omelette Puddle Sprout Weasel Yoghurt Zeppelin Button Capybara Dishcloth Flamingo Gazebo Haddock Igloo \
Jellyfish Marmalade Nugget Pebble Snorkel Wombat Truffle";
const TITLE: [&str; 12] = ["Baron von", "Captain", "Professor", "Lord", "Doctor", "Admiral", "Agent", "Duke of", "Count", "Sir", "Madame", "Inspector"];

/// Characters nobody can see, or that reorder the ones around them.
fn unseen(c: char) -> bool {
    matches!(c, '\u{2028}' | '\u{2029}' | '\u{34f}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{ffa0}' | '\u{e0100}'..='\u{e01ef}')
        || !c.is_ascii_graphic() && c != ' ' && matches!(c.general_category(), Kind::Control | Kind::Format | Kind::Surrogate | Kind::PrivateUse | Kind::Unassigned)
}

/// What JavaScript calls white space, which is a little more than Rust does.
pub fn space(c: char) -> bool { c.is_whitespace() && c != '\u{85}' || c == '\u{feff}' }

pub fn clean(text: &str) -> String { text.chars().filter(|&c| !unseen(c)).collect() }

pub fn clean_name(text: &str) -> String {
    let mut s = String::new();
    let mut gap = false;
    for c in text.chars() { if space(c) { if !gap { s.push(' ') } gap = true } else { gap = false; s.push(c) } }
    let s = clean(&s);
    // Forty of what JavaScript counts as characters.
    let mut n = 0;
    s.trim_matches(space).chars().take_while(|c| { n += c.len_utf16(); n <= 40 }).collect::<String>().trim_matches(space).into()
}

/// Two names that come out the same here look alike.
pub fn fold(text: &str) -> String {
    let bare: String = clean_name(text).nfkd().filter(|c| c.general_category_group() != Group::Mark).collect();
    clean_name(&bare).to_lowercase()
}
pub fn alike(a: &str, b: &str) -> bool { fold(a) == fold(b) }

/// An even pick from n.
fn roll(n: usize) -> usize {
    let top = u32::MAX - u32::MAX % n as u32;
    loop { let r = u32::from_ne_bytes(crate::crypto::random()); if r < top { return r as usize % n } }
}

pub fn random_name(taken: &[String]) -> String {
    let used: Vec<String> = taken.iter().map(|n| fold(n)).collect();
    let one = |list: &'static str| list.split_ascii_whitespace().nth(roll(list.split_ascii_whitespace().count())).unwrap_or("");
    loop {
        let name = match roll(6) {
            0..3 => format!("{} {}", one(FIRST), one(SECOND)),
            3 => format!("{} {} {}", one(FIRST), one(SECOND), 10 + roll(90)),
            _ => format!("{} {}", TITLE[roll(TITLE.len())], one(SECOND)),
        };
        if !used.contains(&fold(&name)) { return name }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_lists_as_the_page() {
        let js = include_str!("../tests/lists/names.js");
        for (name, list) in [("FIRST", FIRST), ("SECOND", SECOND)] {
            let theirs = js.split(&format!("const {name} = '")).nth(1).unwrap().split('\'').next().unwrap();
            assert_eq!(theirs.split(' ').collect::<Vec<_>>(), list.split_ascii_whitespace().collect::<Vec<_>>());
        }
        assert!(TITLE.iter().all(|t| js.contains(&format!("'{t}'"))));
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_name("  Soggy \t\n Lantern\u{200b}\u{202e} "), "Soggy Lantern");
        assert_eq!(clean_name(&"🦙".repeat(30)), "🦙".repeat(20));
        assert!(alike("Söggy Lantern", "SOGGY\u{a0}lantern\u{200d}") && alike("ﬁne", "fine") && !alike("a", "b"));
        assert_eq!(clean("a\u{2800}\u{e000}\u{85}b\u{ad}"), "ab");
    }

    #[test]
    fn random_names_differ() {
        let mut all: Vec<String> = vec![];
        for _ in 0..200 { let n = random_name(&all); assert!(!all.iter().any(|o| alike(o, &n))); assert_eq!(clean_name(&n), n); all.push(n) }
    }
}
