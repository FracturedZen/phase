//! CR 111.11: database-build gate for tokens defined by an Oracle card NAME
//! (`Effect::CreateTokenFromOracleCard`).
//!
//! CR 111.11: "If a spell or ability instructs a player to create a token with a
//! particular name and doesn't define any other characteristics, that token uses
//! the card with that name in the Oracle card reference to determine its
//! characteristics." The parser cannot tell a printed card name ("Tarmogoyf",
//! Disa the Restless) from an unregistered bare descriptor ("Squibnocket") —
//! the two are grammatically identical — so it emits the CR 111.11 shape for
//! both. Only the database build knows which names the Oracle card reference
//! holds.
//!
//! A CR 111.11 token whose name the database does not hold would resolve as a
//! silent no-op while coverage reported the card as supported. It is recorded
//! as an honest `Effect::unimplemented` gap here instead, the same seam
//! `name_copy_gate` uses for CR 707.13 copies by name.

use std::ops::ControlFlow;

use crate::types::ability::{AbilityDefinition, Effect};
use crate::types::ability_visit::{nodes_mut, DefinitionNodeMut};
use crate::types::card::CardFace;

/// Gap name recorded for a CR 111.11 token whose name no card in the database
/// carries. Distinct from the effect's own coverage label.
pub const GAP_NAME: &str = "oracle_card_token_unknown_name";

/// Replace every `Effect::CreateTokenFromOracleCard` on `face` whose name
/// `is_card_name` rejects with an honest gap. Returns whether anything was
/// replaced.
///
/// `is_card_name` answers, for a printed name, whether the database holds a
/// card with that name. The caller owns the lookup because the two database
/// builders index faces differently (`oracle_gen`'s export map, the MTGJSON
/// loader's face index). Every definition the face carries is walked through
/// the same exclusive walk (`ability_visit::nodes_mut`) `name_copy_gate` uses.
pub fn gate_unknown_oracle_token_names(
    face: &mut CardFace,
    is_card_name: &impl Fn(&str) -> bool,
) -> bool {
    let mut changed = false;
    let mut on_node = |node: DefinitionNodeMut<'_>| {
        if let DefinitionNodeMut::Ability(def) = node {
            changed |= gate(def, is_card_name);
        }
        ControlFlow::Continue(())
    };
    for ability in &mut face.abilities {
        let _ = nodes_mut::visit_ability_def(ability, &mut on_node);
    }
    for trigger in &mut face.triggers {
        let _ = nodes_mut::visit_trigger(trigger, &mut on_node);
    }
    for static_def in &mut face.static_abilities {
        let _ = nodes_mut::visit_static(static_def, &mut on_node);
    }
    for replacement in &mut face.replacements {
        let _ = nodes_mut::visit_replacement(replacement, &mut on_node);
    }
    changed
}

fn gate(def: &mut AbilityDefinition, is_card_name: &impl Fn(&str) -> bool) -> bool {
    let Effect::CreateTokenFromOracleCard { name, .. } = &*def.effect else {
        return false;
    };
    if is_card_name(name) {
        return false;
    }
    let fragment = def
        .description
        .clone()
        .unwrap_or_else(|| format!("create a {name} token"));
    *def.effect = Effect::unimplemented(GAP_NAME, fragment);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::oracle::parse_oracle_text;
    use crate::types::triggers::TriggerMode;

    fn upkeep_face(text: &str, name: &str) -> CardFace {
        let parsed = parse_oracle_text(text, name, &[], &["Creature".to_string()], &[]);
        CardFace {
            name: name.to_string(),
            triggers: parsed.triggers,
            ..Default::default()
        }
    }

    fn upkeep_effect(face: &CardFace) -> &Effect {
        let trigger = face
            .triggers
            .iter()
            .find(|t| t.mode == TriggerMode::Phase)
            .expect("reach guard: upkeep trigger parses");
        &trigger
            .execute
            .as_ref()
            .expect("trigger body exists")
            .effect
    }

    /// CR 111.11: a name the Oracle reference holds keeps the token effect.
    #[test]
    fn known_card_name_is_untouched() {
        let mut face = upkeep_face(
            "At the beginning of your upkeep, create a Tarmogoyf token.",
            "Goyf Maker",
        );
        assert!(matches!(
            upkeep_effect(&face),
            Effect::CreateTokenFromOracleCard { name, .. } if name == "Tarmogoyf"
        ));
        let changed = gate_unknown_oracle_token_names(&mut face, &|n: &str| n == "Tarmogoyf");
        assert!(!changed);
        assert!(matches!(
            upkeep_effect(&face),
            Effect::CreateTokenFromOracleCard { .. }
        ));
    }

    /// CR 111.11: a name no card carries is an honest gap, not a silent no-op.
    #[test]
    fn unknown_name_is_gapped() {
        let mut face = upkeep_face(
            "At the beginning of each upkeep, create a Squibnocket token.",
            "Squibnocket Maker",
        );
        let changed = gate_unknown_oracle_token_names(&mut face, &|_: &str| false);
        assert!(changed);
        assert!(matches!(
            upkeep_effect(&face),
            Effect::Unimplemented { name, .. } if name == GAP_NAME
        ));
    }
}
