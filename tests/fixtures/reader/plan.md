---
name: login-rework
status: draft
---

# Login rework

A short plan for moving the login to **passkeys**. Written by Claude, checked by *you*. The old form stays in `src/login/form.rs` until step 4 is done.

> Keep the old sessions valid. Nobody should have to sign in twice on the day we ship.

## What changes

1. Add a passkey table and its migration
2. Ask the browser for a passkey on the login page
   - [x] Chrome and Safari
   - [ ] Firefox on Linux
3. Fall back to the ~~password~~ mail link
4. Remove the old form

See [the other notes](other.md) or [the standard](https://www.w3.org/TR/webauthn-3/).

```rust
pub fn verify(challenge: &Challenge, answer: &Answer) -> Result<User, Refused> {
    let key = keys::find(answer.key_id)?;
    key.check(challenge, &answer.signature)?;
    Ok(key.owner)
}
```

### Who does what

| Step | Files | Risk | Days |
|:-----|-------|:----:|-----:|
| Migration | `migrations/0042_passkeys.sql` | low | 1 |
| Login page | `src/login/page.rs`, `src/login/key.rs` and the form it replaces | medium | 3 |
| Mail link | `src/mail/link.rs` | low | 2 |

---

![A chart](chart.png)

![Remote badge](https://example.com/badge.svg)

<details>raw HTML stays text</details>
