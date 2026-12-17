# winit 0.30.13, patched for Android's soft keyboard

This is `winit` 0.30.13 as published on crates.io (Apache-2.0; see `LICENSE`), used through
`[patch.crates-io]` in `desktop/Cargo.toml` so that the Android client (`desktop/android`, a
GameActivity) takes text from the soft keyboard, Japanese included (issue #31). Every change is
marked `PATCH (hermes-android)`. Apart from `Cargo.toml`, all of them are in
`src/platform_impl/android/`, which is built for Android only: Windows and Linux build the released
code.

The released Android backend drops GameActivity's text events (`InputEvent::TextEvent`), and its
`set_ime_allowed` asks for the keyboard "implicitly", which Android may refuse. GameActivity keeps
the keyboard's text in a buffer of its own (GameTextInput) and reports the whole buffer at each
change, with the part being composed (Japanese before conversion) marked. iced edits its own
fields and takes what the keyboard does as `Ime::Preedit` and `Ime::Commit`, and deletions as key
presses. The patch turns one into the other.

| Where | Change | Why |
| --- | --- | --- |
| `android/ime.rs` (new) | `Bridge`: from each state of the buffer, what was deleted (a count of characters), what was typed, and what is being composed (with its cursor). UTF-16 offsets are turned into byte offsets. `finish` types what is being composed and forgets the buffer, and a read of the old buffer that comes after it is ignored. No winit types, so its tests run on any platform (from `desktop/src/lib.rs`) | GameActivity reports the buffer, not edits, and counts in Java's UTF-16 units |
| `android/mod.rs` `Keyboard`, `keyboard()` | One keyboard state for the process: whether a field takes text, whether `Ime::Enabled` was sent, the password flag, the bridge, and events waiting to be sent | The window and the event loop both use it; Android has one window and one keyboard. The lock is never held while the app's callback runs |
| `mod.rs` `handle_input_event`, `typed`, `send_edits`, `send_ime`, `send_key` | `TextEvent` goes through the bridge: deletions are sent as presses of Backspace (from a device id of -1, Android's virtual keyboard), the rest as `Ime::Preedit` and `Ime::Commit` after an `Ime::Enabled`. The action key (`TextAction`) types what is being composed and is sent as Enter | The released code dropped them. Enter submits a form in iced |
| `mod.rs` `handle_input_event` (`MotionAction::Down`), `finish_typing` | A finger coming down types what is being composed into the field that has it, and empties the keyboard's buffer | The touch may focus another field or move the caret: what the keyboard types next starts there, and the buffer would otherwise hold the old field's text |
| `mod.rs` `Window::set_ime_allowed` | Shows and hides the keyboard explicitly (`show_soft_input(false)`). Allowed again while allowed, it is shown again. Allowing sets the kind of text and empties the buffer. Disallowing types what is being composed and sends `Ime::Disabled` on the loop's next turn | An implicit request is refused after the user puts the keyboard away. iced asks again after a touch on a focused field (`vendor/iced_winit`), so that tapping the field brings it back |
| `mod.rs` `set_editor_info`, `Window::set_ime_purpose`, `Keyboard::composing` | The keyboard is for text, its action is Done, and it does not take the whole screen in landscape. For a password field it is a password keyboard that does not learn, and what it composes is typed at once | GameActivity's default is the same text keyboard everywhere. A keyboard may compose in a password field (Mozc does), and iced shows what is being composed unmasked |
| `mod.rs` `single_iteration` (`MainEvent::InsetsChanged`) | Sends `Resized` again | winit has no event for insets, and the app needs to know when the keyboard or the bars move: it reads them again on a resize |
| `Cargo.toml` | The `[[example]]` and `[[test]]` targets are removed | Those files are not vendored |

Known limits: a keyboard that changes text in the middle of what was typed (correcting a word after
the caret moved within the buffer) is sent as deletions from the end and the text typed again,
which iced applies at its caret: right when the caret is at the end of the buffer, as it is while
typing. Backspace deletes one character (Unicode scalar), so a composed emoji may need more than
one.

To move to a newer winit, copy the new `winit` from the registry over this directory (without
`docs`, `examples` and `tests`) and apply the same changes, or drop the patch once winit's Android
backend passes on GameActivity's text input itself.
