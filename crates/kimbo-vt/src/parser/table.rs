// Ported from Ghostty (MIT), src/terminal/parse_table.zig at vt-1.0.2.

//! The state transition table for the VT parser.
//!
//! Based on the vt100.net state machine (<https://vt100.net/emu/dec_ansi_parser>)
//! with Ghostty's changes: `csi_param` accepts `:` (SGR subparameters), and
//! bytes `0x80..=0xFF` are payload in DCS passthrough and ignored DCS, so a
//! UTF-8 payload cannot be mistaken for an 8-bit C1 control.
//!
//! The table is built at compile time. It is indexed `[state][byte]` and each
//! entry packs the next state (low 4 bits) and the transition action (high 4
//! bits) into one byte, so the whole table is 14 x 256 = 3.5 KiB.
//!
//! The `Ground` row is never consulted: the parser handles ground itself,
//! decoding UTF-8 and printing ASCII runs, exactly as Ghostty's stream layer
//! does before it ever reaches the state machine. The row stays at its
//! default (stay in `Ground`, do nothing).

/// Parser states, as in the vt100.net diagram.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum State {
    Ground,
    Escape,
    EscapeIntermediate,
    CsiEntry,
    CsiIntermediate,
    CsiParam,
    CsiIgnore,
    DcsEntry,
    DcsParam,
    DcsIntermediate,
    DcsPassthrough,
    DcsIgnore,
    OscString,
    SosPmApcString,
}

pub(crate) const STATE_COUNT: usize = 14;

const STATES: [State; STATE_COUNT] = [
    State::Ground,
    State::Escape,
    State::EscapeIntermediate,
    State::CsiEntry,
    State::CsiIntermediate,
    State::CsiParam,
    State::CsiIgnore,
    State::DcsEntry,
    State::DcsParam,
    State::DcsIntermediate,
    State::DcsPassthrough,
    State::DcsIgnore,
    State::OscString,
    State::SosPmApcString,
];

/// What a transition does with the byte that caused it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Action {
    None,
    Ignore,
    Execute,
    Collect,
    Param,
    EscDispatch,
    CsiDispatch,
    Put,
    OscPut,
    ApcPut,
}

const ACTIONS: [Action; 10] = [
    Action::None,
    Action::Ignore,
    Action::Execute,
    Action::Collect,
    Action::Param,
    Action::EscDispatch,
    Action::CsiDispatch,
    Action::Put,
    Action::OscPut,
    Action::ApcPut,
];

/// One packed table entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Transition(u8);

impl Transition {
    const fn new(state: State, action: Action) -> Self {
        Transition(state as u8 | (action as u8) << 4)
    }

    #[inline]
    pub(crate) fn state(self) -> State {
        STATES[usize::from(self.0 & 0x0F)]
    }

    #[inline]
    pub(crate) fn action(self) -> Action {
        ACTIONS[usize::from(self.0 >> 4)]
    }
}

type Table = [[Transition; 256]; STATE_COUNT];

/// The transition table: `TABLE[state as usize][byte as usize]`.
pub(crate) static TABLE: Table = gen_table();

const fn single(t: &mut Table, c: u8, s0: State, s1: State, a: Action) {
    t[s0 as usize][c as usize] = Transition::new(s1, a);
}

const fn range(t: &mut Table, from: u8, to: u8, s0: State, s1: State, a: Action) {
    let mut i = from as usize;
    while i <= to as usize {
        t[s0 as usize][i] = Transition::new(s1, a);
        i += 1;
    }
}

const fn gen_table() -> Table {
    use Action as A;
    use State as S;

    // Every entry starts as "stay in this state, do nothing".
    let mut t = [[Transition::new(S::Ground, A::None); 256]; STATE_COUNT];
    let mut s = 0;
    while s < STATE_COUNT {
        let mut c = 0;
        while c < 256 {
            t[s][c] = Transition::new(STATES[s], A::None);
            c += 1;
        }
        s += 1;
    }

    // Anywhere transitions (every state except ground, which the parser
    // handles itself).
    let mut s = 1;
    while s < STATE_COUNT {
        let src = STATES[s];

        // anywhere => ground
        single(&mut t, 0x18, src, S::Ground, A::Execute);
        single(&mut t, 0x1A, src, S::Ground, A::Execute);
        range(&mut t, 0x80, 0x8F, src, S::Ground, A::Execute);
        range(&mut t, 0x91, 0x97, src, S::Ground, A::Execute);
        single(&mut t, 0x99, src, S::Ground, A::Execute);
        single(&mut t, 0x9A, src, S::Ground, A::Execute);
        single(&mut t, 0x9C, src, S::Ground, A::None);

        // anywhere => escape
        single(&mut t, 0x1B, src, S::Escape, A::None);

        // anywhere => sos_pm_apc_string
        single(&mut t, 0x98, src, S::SosPmApcString, A::None);
        single(&mut t, 0x9E, src, S::SosPmApcString, A::None);
        single(&mut t, 0x9F, src, S::SosPmApcString, A::None);

        // anywhere => csi_entry
        single(&mut t, 0x9B, src, S::CsiEntry, A::None);

        // anywhere => dcs_entry
        single(&mut t, 0x90, src, S::DcsEntry, A::None);

        // anywhere => osc_string
        single(&mut t, 0x9D, src, S::OscString, A::None);

        s += 1;
    }

    escape_and_string_states(&mut t);
    dcs_states(&mut t);
    csi_states(&mut t);
    t
}

/// The transitions out of the states of ESC, OSC, and the SOS, PM and APC strings.
const fn escape_and_string_states(t: &mut Table) {
    use Action as A;
    use State as S;

    // escape_intermediate
    {
        let src = S::EscapeIntermediate;
        single(t, 0x19, src, src, A::Execute);
        range(t, 0, 0x17, src, src, A::Execute);
        range(t, 0x1C, 0x1F, src, src, A::Execute);
        range(t, 0x20, 0x2F, src, src, A::Collect);
        single(t, 0x7F, src, src, A::Ignore);

        // => ground
        range(t, 0x30, 0x7E, src, S::Ground, A::EscDispatch);
    }

    // sos_pm_apc_string
    {
        let src = S::SosPmApcString;
        single(t, 0x19, src, src, A::ApcPut);
        range(t, 0, 0x17, src, src, A::ApcPut);
        range(t, 0x1C, 0x1F, src, src, A::ApcPut);
        range(t, 0x20, 0x7F, src, src, A::ApcPut);
    }

    // escape
    {
        let src = S::Escape;
        single(t, 0x19, src, src, A::Execute);
        range(t, 0, 0x17, src, src, A::Execute);
        range(t, 0x1C, 0x1F, src, src, A::Execute);
        single(t, 0x7F, src, src, A::Ignore);

        // => ground
        range(t, 0x30, 0x4F, src, S::Ground, A::EscDispatch);
        range(t, 0x51, 0x57, src, S::Ground, A::EscDispatch);
        range(t, 0x60, 0x7E, src, S::Ground, A::EscDispatch);
        single(t, 0x59, src, S::Ground, A::EscDispatch);
        single(t, 0x5A, src, S::Ground, A::EscDispatch);
        single(t, 0x5C, src, S::Ground, A::EscDispatch);

        // => escape_intermediate
        range(t, 0x20, 0x2F, src, S::EscapeIntermediate, A::Collect);

        // => sos_pm_apc_string
        single(t, 0x58, src, S::SosPmApcString, A::None);
        single(t, 0x5E, src, S::SosPmApcString, A::None);
        single(t, 0x5F, src, S::SosPmApcString, A::None);

        // => dcs_entry
        single(t, 0x50, src, S::DcsEntry, A::None);

        // => csi_entry
        single(t, 0x5B, src, S::CsiEntry, A::None);

        // => osc_string
        single(t, 0x5D, src, S::OscString, A::None);
    }

    // osc_string
    {
        let src = S::OscString;
        single(t, 0x19, src, src, A::Ignore);
        range(t, 0, 0x06, src, src, A::Ignore);
        range(t, 0x08, 0x17, src, src, A::Ignore);
        range(t, 0x1C, 0x1F, src, src, A::Ignore);
        range(t, 0x20, 0xFF, src, src, A::OscPut);

        // xterm accepts either BEL or ST to end an OSC string.
        single(t, 0x07, src, S::Ground, A::None);
    }
}

/// The transitions out of the states of DCS.
const fn dcs_states(t: &mut Table) {
    use Action as A;
    use State as S;

    // dcs_entry
    {
        let src = S::DcsEntry;
        single(t, 0x19, src, src, A::Ignore);
        range(t, 0, 0x17, src, src, A::Ignore);
        range(t, 0x1C, 0x1F, src, src, A::Ignore);
        single(t, 0x7F, src, src, A::Ignore);

        // => dcs_intermediate
        range(t, 0x20, 0x2F, src, S::DcsIntermediate, A::Collect);

        // => dcs_ignore
        single(t, 0x3A, src, S::DcsIgnore, A::None);

        // => dcs_param
        range(t, 0x30, 0x39, src, S::DcsParam, A::Param);
        single(t, 0x3B, src, S::DcsParam, A::Param);
        range(t, 0x3C, 0x3F, src, S::DcsParam, A::Collect);

        // => dcs_passthrough
        range(t, 0x40, 0x7E, src, S::DcsPassthrough, A::None);
    }

    // dcs_intermediate
    {
        let src = S::DcsIntermediate;
        single(t, 0x19, src, src, A::Ignore);
        range(t, 0, 0x17, src, src, A::Ignore);
        range(t, 0x1C, 0x1F, src, src, A::Ignore);
        range(t, 0x20, 0x2F, src, src, A::Collect);
        single(t, 0x7F, src, src, A::Ignore);

        // => dcs_ignore
        range(t, 0x30, 0x3F, src, S::DcsIgnore, A::None);

        // => dcs_passthrough
        range(t, 0x40, 0x7E, src, S::DcsPassthrough, A::None);
    }

    // dcs_ignore
    {
        let src = S::DcsIgnore;
        single(t, 0x19, src, src, A::Ignore);
        range(t, 0, 0x17, src, src, A::Ignore);
        range(t, 0x1C, 0x1F, src, src, A::Ignore);

        // High bytes are ignored payload, overriding the anywhere C1
        // transitions: a UTF-8 payload in an ignored DCS must not start a
        // live sequence mid-string (for example 0x9B => csi_entry).
        range(t, 0x80, 0xFF, src, src, A::Ignore);
    }

    // dcs_param
    {
        let src = S::DcsParam;
        single(t, 0x19, src, src, A::Ignore);
        range(t, 0, 0x17, src, src, A::Ignore);
        range(t, 0x1C, 0x1F, src, src, A::Ignore);
        range(t, 0x30, 0x39, src, src, A::Param);
        single(t, 0x3B, src, src, A::Param);
        single(t, 0x7F, src, src, A::Ignore);

        // => dcs_ignore
        single(t, 0x3A, src, S::DcsIgnore, A::None);
        range(t, 0x3C, 0x3F, src, S::DcsIgnore, A::None);

        // => dcs_intermediate
        range(t, 0x20, 0x2F, src, S::DcsIntermediate, A::Collect);

        // => dcs_passthrough
        range(t, 0x40, 0x7E, src, S::DcsPassthrough, A::None);
    }

    // dcs_passthrough
    {
        let src = S::DcsPassthrough;
        single(t, 0x19, src, src, A::Put);
        range(t, 0, 0x17, src, src, A::Put);
        range(t, 0x1C, 0x1F, src, src, A::Put);
        range(t, 0x20, 0x7E, src, src, A::Put);
        single(t, 0x7F, src, src, A::Ignore);

        // High bytes are payload data, overriding the anywhere C1
        // transitions, like osc_string below. DCS payloads carry UTF-8 text
        // (for example tmux control mode pane content). This includes 0x9C:
        // a raw 0x9C is indistinguishable from a UTF-8 continuation byte
        // ("U with diaeresis" is 0xC3 0x9C), and 8-bit C1 controls are not
        // honored in ground either. DCS ends with 7-bit ST (ESC \) or aborts
        // with CAN/SUB, which are unaffected.
        range(t, 0x80, 0xFF, src, src, A::Put);
    }
}

/// The transitions out of the states of CSI.
const fn csi_states(t: &mut Table) {
    use Action as A;
    use State as S;

    // csi_param
    {
        let src = S::CsiParam;
        single(t, 0x19, src, src, A::Execute);
        range(t, 0, 0x17, src, src, A::Execute);
        range(t, 0x1C, 0x1F, src, src, A::Execute);
        range(t, 0x30, 0x39, src, src, A::Param);
        single(t, 0x3A, src, src, A::Param);
        single(t, 0x3B, src, src, A::Param);
        single(t, 0x7F, src, src, A::Ignore);

        // => ground
        range(t, 0x40, 0x7E, src, S::Ground, A::CsiDispatch);

        // => csi_ignore
        range(t, 0x3C, 0x3F, src, S::CsiIgnore, A::None);

        // => csi_intermediate
        range(t, 0x20, 0x2F, src, S::CsiIntermediate, A::Collect);
    }

    // csi_ignore
    {
        let src = S::CsiIgnore;
        single(t, 0x19, src, src, A::Execute);
        range(t, 0, 0x17, src, src, A::Execute);
        range(t, 0x1C, 0x1F, src, src, A::Execute);
        range(t, 0x20, 0x3F, src, src, A::Ignore);
        single(t, 0x7F, src, src, A::Ignore);

        // => ground
        range(t, 0x40, 0x7E, src, S::Ground, A::None);
    }

    // csi_intermediate
    {
        let src = S::CsiIntermediate;
        single(t, 0x19, src, src, A::Execute);
        range(t, 0, 0x17, src, src, A::Execute);
        range(t, 0x1C, 0x1F, src, src, A::Execute);
        range(t, 0x20, 0x2F, src, src, A::Collect);
        single(t, 0x7F, src, src, A::Ignore);

        // => ground
        range(t, 0x40, 0x7E, src, S::Ground, A::CsiDispatch);

        // => csi_ignore
        range(t, 0x30, 0x3F, src, S::CsiIgnore, A::None);
    }

    // csi_entry
    {
        let src = S::CsiEntry;
        single(t, 0x19, src, src, A::Execute);
        range(t, 0, 0x17, src, src, A::Execute);
        range(t, 0x1C, 0x1F, src, src, A::Execute);
        single(t, 0x7F, src, src, A::Ignore);

        // => ground
        range(t, 0x40, 0x7E, src, S::Ground, A::CsiDispatch);

        // => csi_ignore
        single(t, 0x3A, src, S::CsiIgnore, A::None);

        // => csi_intermediate
        range(t, 0x20, 0x2F, src, S::CsiIntermediate, A::Collect);

        // => csi_param
        range(t, 0x30, 0x39, src, S::CsiParam, A::Param);
        single(t, 0x3B, src, S::CsiParam, A::Param);
        range(t, 0x3C, 0x3F, src, S::CsiParam, A::Collect);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(state: State, byte: u8) -> (State, Action) {
        let t = TABLE[state as usize][byte as usize];
        (t.state(), t.action())
    }

    #[test]
    fn packing_round_trips_for_every_entry() {
        for state in STATES {
            for byte in 0..=255u8 {
                let (s, a) = at(state, byte);
                let packed = Transition::new(s, a);
                assert_eq!(packed, TABLE[state as usize][byte as usize]);
            }
        }
    }

    #[test]
    fn dcs_passthrough_high_bytes_are_payload() {
        // A raw 0x9C is indistinguishable from a UTF-8 continuation byte.
        for c in 0x80..=0xFFu8 {
            assert_eq!(
                at(State::DcsPassthrough, c),
                (State::DcsPassthrough, Action::Put),
                "byte {c:#x}"
            );
        }
    }

    #[test]
    fn dcs_ignore_high_bytes_are_ignored_payload() {
        for c in 0x80..=0xFFu8 {
            assert_eq!(
                at(State::DcsIgnore, c),
                (State::DcsIgnore, Action::Ignore),
                "byte {c:#x}"
            );
        }
    }

    #[test]
    fn dcs_passthrough_esc_can_sub_still_exit() {
        assert_eq!(at(State::DcsPassthrough, 0x1B).0, State::Escape);
        assert_eq!(at(State::DcsPassthrough, 0x18).0, State::Ground);
        assert_eq!(at(State::DcsPassthrough, 0x1A).0, State::Ground);
    }

    #[test]
    fn osc_string_takes_high_bytes_as_payload() {
        for c in 0x20..=0xFFu8 {
            assert_eq!(
                at(State::OscString, c),
                (State::OscString, Action::OscPut),
                "byte {c:#x}"
            );
        }
        assert_eq!(at(State::OscString, 0x07), (State::Ground, Action::None));
    }

    #[test]
    fn apc_string_c1_terminator_and_ignored_high_bytes() {
        assert_eq!(
            at(State::SosPmApcString, 0x9C),
            (State::Ground, Action::None)
        );
        assert_eq!(
            at(State::SosPmApcString, 0xA0),
            (State::SosPmApcString, Action::None)
        );
        assert_eq!(
            at(State::SosPmApcString, b'a'),
            (State::SosPmApcString, Action::ApcPut)
        );
    }

    #[test]
    fn colon_is_a_csi_parameter_byte() {
        assert_eq!(at(State::CsiParam, b':'), (State::CsiParam, Action::Param));
        // Straight after "ESC [" a colon is invalid and the sequence is ignored.
        assert_eq!(at(State::CsiEntry, b':'), (State::CsiIgnore, Action::None));
    }

    #[test]
    fn c1_controls_act_from_any_non_ground_state() {
        assert_eq!(at(State::Escape, 0x9B), (State::CsiEntry, Action::None));
        assert_eq!(at(State::CsiParam, 0x85), (State::Ground, Action::Execute));
        assert_eq!(at(State::CsiParam, 0x9D), (State::OscString, Action::None));
    }
}
