//! What `text!` does with what comes after its `;`: a text of ours is translated, and anything
//! else stays as it is. Which one it is, is decided by the type (autoref specialization).

use std::fmt::Display;

use crate::{ToValue, Value};

#[derive(Debug)]
pub struct Detail<'a, T: ?Sized>(pub &'a T);

pub trait Ours {
    fn value(&self) -> Value;
}

impl<T: ToValue + ?Sized> Ours for Detail<'_, T> {
    fn value(&self) -> Value {
        match self.0.to_value() {
            // Not a count here.
            Value::Number(n) => Value::Plain(n.to_string()),
            value => value,
        }
    }
}

pub trait Words {
    fn value(&self) -> Value;
}

impl<T: Display + ?Sized> Words for &Detail<'_, T> {
    fn value(&self) -> Value {
        Value::Plain(self.0.to_string())
    }
}
