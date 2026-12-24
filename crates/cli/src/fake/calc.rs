//! The pretend Calculator, for `deskhawk --fake demo`. `open calc` brings it
//! up, digits and signs typed into it make a sum, and `=` works it out.

use std::time::Instant;

use deskhawk_core::{ChangeKind, Effect, Rect};

use super::{element, Inner, Outcome};

/// What `open` takes for it, and the program its window belongs to, both as
/// on Windows.
pub const TARGET: &str = "calc";
pub const APP: &str = "calculatorapp";
/// The name of the display in the program, the same in every language.
const DISPLAY: &str = "CalculatorResults";

/// A sum such as `12*12`, worked out from left to right as the standard
/// Calculator does it. `None` when it is no sum.
fn worked_out(sum: &str) -> Option<i64> {
    let mut numbers = sum.split(['+', '-', '*']);
    let mut total: i64 = numbers.next()?.parse().ok()?;
    for (sign, number) in sum.matches(['+', '-', '*']).zip(numbers) {
        let number: i64 = number.parse().ok()?;
        total = match sign {
            "+" => total.checked_add(number)?,
            "-" => total.checked_sub(number)?,
            _ => total.checked_mul(number)?,
        };
    }
    Some(total)
}

impl Inner {
    /// Give the window its display, when it is a Calculator.
    pub(super) fn furnish(&mut self, id: u64) {
        let Some(window) = self.windows.iter_mut().find(|w| w.info.id == id) else {
            return;
        };
        if window.info.app != APP {
            return;
        }
        let r = format!("e{}", 0x1000 + id);
        let rect = Rect::new(320, 260, 600, 60);
        let mut display = element(&r, "text", "Display is 0", rect, 1, &[], &[]);
        display.aid = DISPLAY.into();
        window.elements.push(display);
        window.generation = 1;
    }

    /// Text for the window with this id. `None` when it is no Calculator.
    pub(super) fn count(&mut self, started: Instant, id: u64, text: &str) -> Option<Outcome> {
        let window = self.windows.iter_mut().find(|w| w.info.id == id)?;
        if window.info.app != APP {
            return None;
        }
        let sum = self.sums.entry(id).or_default();
        let (typed, done) = match text.strip_suffix('=') {
            Some(typed) => (typed, true),
            None => (text, false),
        };
        sum.push_str(typed);
        // The display has the number that was typed last, or the result.
        let shown = if done {
            match worked_out(&std::mem::take(sum)) {
                Some(result) => result.to_string(),
                None => "0".into(),
            }
        } else {
            let last = sum.rsplit(['+', '-', '*']).find(|n| !n.is_empty());
            last.unwrap_or("0").to_string()
        };
        let display = window.elements.iter_mut().find(|e| e.aid == DISPLAY)?;
        let to = format!("Display is {shown}");
        if display.name == to {
            return Some(Outcome::done(Effect::NoChange, "input"));
        }
        let from = std::mem::replace(&mut display.name, to.clone());
        let kind = ChangeKind::ElementChanged {
            r: display.r.clone(),
            role: display.role.clone(),
            name: from.clone(),
            field: "name".into(),
            from,
            to,
        };
        self.push(started, id, kind);
        Some(Outcome::done(Effect::Confirmed, "input"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sum_is_worked_out_from_left_to_right() {
        assert_eq!(worked_out("12*12"), Some(144));
        assert_eq!(worked_out("2+3*4-1"), Some(19));
        assert_eq!(worked_out("7"), Some(7));
        for no_sum in ["", "2+", "two", "2**3"] {
            assert_eq!(worked_out(no_sum), None, "{no_sum}");
        }
    }
}
