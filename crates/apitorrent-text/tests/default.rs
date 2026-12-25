//! The process's own language. In a file of its own: it holds for the whole process.

use apitorrent_text::{Language, current, set_default, text, with_language};

#[test]
fn a_program_that_one_person_uses_has_a_language() {
    let why = text!("a name that nobody translated: {name}", name = "x"; "EIO");
    assert_eq!(serde_json::to_value(&why).unwrap(), why.to_string());

    set_default(Some(Language::French));
    assert_eq!(current(), Some(Language::French));
    let sent = serde_json::to_value(&why).unwrap();
    assert!(sent.as_str().unwrap().contains(apitorrent_text::DETAIL));
    assert!(!why.shown().contains(apitorrent_text::DETAIL));
    assert!(why.shown().contains("EIO"));

    // Someone in particular comes first, and plain English is a choice too.
    with_language(Some(Language::Russian), || {
        assert_eq!(current(), Some(Language::Russian));
    });
    with_language(None, || assert_eq!(current(), None));

    set_default(None);
    assert_eq!(current(), None);
}
