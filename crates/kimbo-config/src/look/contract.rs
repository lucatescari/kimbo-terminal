//! `theme-tokens.json` at the repo root is the contract the web side of the
//! design system reads. These tests keep it equal to the Rust code.

#[cfg(test)]
mod tests {
    use crate::look::derive::{
        CONTRAST_MAX, CONTRAST_RATIO, T3_MIN, T3_STEP, TEXT_STEPS_DARK, TEXT_STEPS_LIGHT,
    };
    use crate::look::{
        builtin, derive_rule, TokenKey, LEGACY_KEY_MAP, LEGACY_UNUSED_KEYS, SURFACE_STEPS_DARK,
        SURFACE_STEPS_LIGHT,
    };
    use serde_json::Value;
    use std::collections::BTreeSet;

    fn contract() -> Value {
        serde_json::from_str(include_str!("../../../../theme-tokens.json"))
            .expect("theme-tokens.json is valid JSON")
    }

    fn entries(v: &Value) -> &Vec<Value> {
        v["tokens"].as_array().unwrap()
    }

    fn f(v: &Value) -> f64 {
        v.as_f64().unwrap()
    }

    #[test]
    fn contract_lists_every_token_once() {
        let c = contract();
        assert_eq!(c["version"], 2);
        let keys: Vec<&str> = entries(&c)
            .iter()
            .map(|e| e["key"].as_str().unwrap())
            .collect();
        let want: Vec<&str> = TokenKey::ALL.iter().map(|k| k.json_key()).collect();
        assert_eq!(keys, want);
    }

    #[test]
    fn contract_values_match_builtins() {
        let c = contract();
        let (dark, light) = (
            builtin("kimbo-dark").unwrap().tokens,
            builtin("kimbo-light").unwrap().tokens,
        );
        for (e, key) in entries(&c).iter().zip(TokenKey::ALL) {
            assert_eq!(e["dark"], dark.get(key).to_hex(), "dark {key:?}");
            assert_eq!(e["light"], light.get(key).to_hex(), "light {key:?}");
            for field in ["role", "group"] {
                assert!(
                    !e[field].as_str().unwrap_or_default().is_empty(),
                    "{key:?} {field}"
                );
            }
        }
    }

    #[test]
    fn contract_legacy_keys_match_map() {
        let c = contract();
        let got: BTreeSet<(String, String)> = entries(&c)
            .iter()
            .filter_map(|e| {
                Some((
                    e["legacyKey"].as_str()?.to_string(),
                    e["key"].as_str()?.to_string(),
                ))
            })
            .collect();
        let want: BTreeSet<(String, String)> = LEGACY_KEY_MAP
            .iter()
            .map(|(name, key)| (name.to_string(), key.json_key().to_string()))
            .collect();
        assert_eq!(got, want);
        let unused: Vec<&str> = c["legacyUnused"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(unused, LEGACY_UNUSED_KEYS);
    }

    #[test]
    fn contract_derivation_matches_code() {
        let c = contract();
        for (e, key) in entries(&c).iter().zip(TokenKey::ALL) {
            assert_eq!(e["derive"], derive_rule(key), "{key:?}");
        }
        let k = &c["constants"];
        for (base, steps) in [
            ("dark", &SURFACE_STEPS_DARK),
            ("light", &SURFACE_STEPS_LIGHT),
        ] {
            let got = k["surfaceSteps"][base].as_object().unwrap();
            assert_eq!(got.len(), steps.len(), "{base}");
            for (key, dl, da, db) in steps {
                let t = got[key.json_key()].as_array().unwrap();
                assert_eq!(
                    [f(&t[0]), f(&t[1]), f(&t[2])],
                    [*dl, *da, *db],
                    "{base} {key:?}"
                );
            }
        }
        for (base, (t2, t3)) in [("dark", TEXT_STEPS_DARK), ("light", TEXT_STEPS_LIGHT)] {
            let t = k["textSteps"][base].as_array().unwrap();
            assert_eq!([f(&t[0]), f(&t[1])], [t2, t3], "{base}");
        }
        let floor = &k["contrastFloor"];
        assert_eq!(f(&floor["max"]), CONTRAST_MAX);
        assert_eq!(f(&floor["ratio"]), CONTRAST_RATIO);
        assert_eq!(f(&floor["step"]), T3_STEP);
        assert_eq!(f(&floor["minT3"]), T3_MIN);
    }
}
