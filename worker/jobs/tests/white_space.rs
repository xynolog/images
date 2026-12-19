//! White space, as Protocol's tables count it: what Unicode gives the
//! White_Space property. The crate asks `char::is_whitespace`, and so do the
//! `trim` and the `split_whitespace` of a string.

use std::ops::RangeInclusive;

/// The twenty-five characters with the White_Space property.
const WHITE_SPACE: [RangeInclusive<char>; 10] = [
    '\u{0009}'..='\u{000D}',
    '\u{0020}'..='\u{0020}',
    '\u{0085}'..='\u{0085}',
    '\u{00A0}'..='\u{00A0}',
    '\u{1680}'..='\u{1680}',
    '\u{2000}'..='\u{200A}',
    '\u{2028}'..='\u{2029}',
    '\u{202F}'..='\u{202F}',
    '\u{205F}'..='\u{205F}',
    '\u{3000}'..='\u{3000}',
];

#[test]
fn every_character_rust_calls_white_space_has_the_property_and_every_one_with_it_is_called_so() {
    let called: Vec<char> = ('\0'..=char::MAX).filter(|it| it.is_whitespace()).collect();
    let with_the_property: Vec<char> = WHITE_SPACE.into_iter().flatten().collect();
    assert_eq!(with_the_property.len(), 25);
    assert_eq!(called, with_the_property);
}
