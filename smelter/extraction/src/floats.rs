//! Floats compared and summed as the Python Smelter compared and summed them,
//! so that the two derive the same numbers from the same words, and a stored
//! text's items are where they were.

use std::cmp::Ordering;

/// The order Python sorts floats in, where -0.0 and 0.0 are one, made total:
/// adding 0.0 makes -0.0 0.0, and `total_cmp` puts a NaN, which Python leaves
/// unordered, at an end.
pub(crate) fn ascending(a: f64, b: f64) -> Ordering {
    (a + 0.0).total_cmp(&(b + 0.0))
}

/// The least of some floats as Python's `min` finds it: the first of them
/// that no later one is below.
pub(crate) fn least(values: impl IntoIterator<Item = f64>) -> f64 {
    let mut values = values.into_iter();
    let first = values.next().expect("the least of no floats");
    values.fold(
        first,
        |least, value| if value < least { value } else { least },
    )
}

/// The greatest of some floats as Python's `max` finds it: the first of them
/// that no later one is above.
pub(crate) fn greatest(values: impl IntoIterator<Item = f64>) -> f64 {
    let mut values = values.into_iter();
    let first = values.next().expect("the greatest of no floats");
    values.fold(
        first,
        |greatest, value| if value > greatest { value } else { greatest },
    )
}

/// The sum Python's `sum` gives of floats from 3.12 on: Neumaier's
/// compensated summation, whose correction is added once, at the end, where it
/// is neither zero nor infinite.
pub(crate) fn sum(values: &[f64]) -> f64 {
    let mut total = 0.0;
    let mut lost = 0.0;
    for &value in values {
        let next = total + value;
        lost += if f64::abs(total) >= f64::abs(value) {
            (total - next) + value
        } else {
            (value - next) + total
        };
        total = next;
    }
    if lost != 0.0 && lost.is_finite() {
        total + lost
    } else {
        total
    }
}
