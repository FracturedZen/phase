use crate::game::filter::{matches_target_filter, FilterContext};
use crate::game::game_object::ObjectIncarnationRefExt;
use crate::game::targeting;
use crate::types::ability::{
    DelayedTriggerCondition, Effect, EffectError, EffectKind, ReplacementDefinition,
    ResolvedAbility, TargetFilter, TriggerDefinition,
};
use crate::types::events::GameEvent;
use crate::types::game_state::{GameState, WaitingFor};
use crate::types::identifiers::{ObjectId, ObjectIncarnationRef, LEGACY_INCARNATION};
use crate::types::zones::Zone;

/// CR 609.7a: Choose a source of damage: a permanent, a spell on the stack, a
/// face-up command-zone object, or an object referred to by an object on the
/// stack, by a waiting replacement or prevention effect, or by a waiting delayed
/// triggered ability (even if it is no longer in the zone it used to be in).
pub fn resolve(
    state: &mut GameState,
    ability: &ResolvedAbility,
    events: &mut Vec<GameEvent>,
) -> Result<(), EffectError> {
    let source_filter = match &ability.effect {
        Effect::ChooseDamageSource { source_filter } => source_filter.clone(),
        _ => {
            return Err(EffectError::InvalidParam(
                "expected ChooseDamageSource effect".to_string(),
            ))
        }
    };

    let options = damage_source_options(state, ability, &source_filter);
    state.set_waiting_for(WaitingFor::DamageSourceChoice {
        player: ability.controller,
        source_filter,
        options,
    });
    events.push(GameEvent::EffectResolved {
        kind: EffectKind::from(&ability.effect),
        source_id: ability.source_id,
        subject: None,
    });
    Ok(())
}

/// CR 609.7a: Enumerate the objects the controller may choose as a damage source
/// (battlefield, stack, command zone, and objects referred to by pending
/// objects/effects) matching `source_filter`. Shared with
/// `create_damage_replacement::resolve` and `prevent_damage::resolve`, which
/// prompt the same choice for an inline "a source of your choice" damage shield.
pub(crate) fn damage_source_options(
    state: &GameState,
    ability: &ResolvedAbility,
    source_filter: &TargetFilter,
) -> Vec<ObjectId> {
    let ctx = FilterContext::from_source_with_controller(ability.source_id, ability.controller);
    let mut options: Vec<ObjectId> = Vec::new();
    for id in [Zone::Battlefield, Zone::Stack]
        .into_iter()
        .flat_map(|zone| targeting::zone_object_ids(state, zone))
        .chain(state.command_zone.iter().copied())
        .chain(referred_by_pending_objects(state))
    {
        if !options.contains(&id)
            && state.objects.contains_key(&id)
            && matches_target_filter(state, id, source_filter, &ctx)
        {
            options.push(id);
        }
    }
    options
}

/// CR 609.7a + CR 609.7b + CR 400.7: Resolve the exact incarnation of a chosen
/// damage source. A permanent on the battlefield, a spell on the stack, or an
/// object in the command zone uses its live incarnation. A departed object
/// offered because a pending stack object, delayed trigger, or waiting shield
/// refers to it uses the incarnation carried by that pending reference (such as
/// an activated ability's pre-cost `announced_source_incarnation`, a triggered
/// ability's `trigger_source_incarnation`, or a waiting shield's
/// `chosen_damage_source`), falling back to the object's current incarnation
/// only when no pending reference recorded one.
pub(crate) fn chosen_source_incarnation(
    state: &GameState,
    source_id: ObjectId,
) -> Option<ObjectIncarnationRef> {
    let obj = state.objects.get(&source_id)?;
    if matches!(obj.zone, Zone::Battlefield | Zone::Stack)
        || state.command_zone.contains(&source_id)
    {
        return Some(ObjectIncarnationRef::from_object(obj));
    }
    referred_incarnation_for(state, source_id)
        .or_else(|| Some(ObjectIncarnationRef::from_object(obj)))
}

/// CR 609.7a: Look up the incarnation recorded for `source_id` on a pending
/// stack object, delayed triggered ability, or waiting replacement/prevention
/// shield.
fn referred_incarnation_for(
    state: &GameState,
    source_id: ObjectId,
) -> Option<ObjectIncarnationRef> {
    for entry in state.stack.iter().rev() {
        if let Some(ability) = entry.ability() {
            if entry.source_id == source_id {
                if let Some(incarnation) = ability_source_incarnation(ability) {
                    return Some(ObjectIncarnationRef::of(source_id, incarnation));
                }
            }
            if let Some(pin) = ability_target_incarnation(ability, source_id) {
                return Some(pin);
            }
        }
    }
    for delayed in &state.delayed_triggers {
        if delayed.source_id == source_id {
            if let Some(incarnation) = ability_source_incarnation(&delayed.ability) {
                return Some(ObjectIncarnationRef::of(source_id, incarnation));
            }
        }
        if let Some(pin) = ability_target_incarnation(&delayed.ability, source_id) {
            return Some(pin);
        }
    }
    for shield in waiting_shields(state) {
        if let Some(chosen) = shield.chosen_damage_source {
            if chosen.object_id == source_id && chosen.incarnation != LEGACY_INCARNATION {
                return Some(chosen);
            }
        }
    }
    None
}

fn ability_source_incarnation(ability: &ResolvedAbility) -> Option<u64> {
    ability
        .trigger_source_incarnation()
        .or(ability.announced_source_incarnation)
        .or(ability.source_incarnation)
        .filter(|&inc| inc != LEGACY_INCARNATION)
}

fn ability_target_incarnation(
    ability: &ResolvedAbility,
    target_id: ObjectId,
) -> Option<ObjectIncarnationRef> {
    if let Some(pin) = ability
        .target_pins
        .iter()
        .flatten()
        .chain(ability.target_incarnations.iter())
        .copied()
        .find(|r| r.object_id == target_id && r.incarnation != LEGACY_INCARNATION)
    {
        return Some(pin);
    }
    for (_, child) in ability.child_links() {
        if let Some(pin) = ability_target_incarnation(child, target_id) {
            return Some(pin);
        }
    }
    None
}

/// Waiting replacement and prevention shields (both pending player/global
/// shields and resolution-installed object shields) that have not been consumed.
fn waiting_shields(state: &GameState) -> impl Iterator<Item = &ReplacementDefinition> {
    state
        .pending_damage_replacements
        .iter()
        .chain(
            state
                .objects
                .values()
                .flat_map(|obj| obj.replacement_definitions.iter_unchecked())
                .filter(|def| def.is_resolution_installed()),
        )
        .filter(|def| !def.is_consumed)
}

/// CR 609.7a: objects referred to by an object on the stack (its source and its
/// object targets), by a delayed triggered ability waiting to trigger (its
/// source, condition referents, and object targets), or by a replacement or
/// prevention effect waiting to apply (a specific damage source it names,
/// including qualified chosen-source shields). Only these exact references are
/// offered; unrelated cards in other zones are not.
fn referred_by_pending_objects(state: &GameState) -> Vec<ObjectId> {
    let mut referred = Vec::new();
    for entry in state.stack.iter() {
        referred.push(entry.source_id);
        if let Some(ability) = entry.ability() {
            push_ability_object_targets(ability, &mut referred);
        }
    }
    for delayed in &state.delayed_triggers {
        referred.push(delayed.source_id);
        push_delayed_condition_objects(&delayed.condition, &mut referred);
        push_ability_object_targets(&delayed.ability, &mut referred);
    }
    // The object map iterates in hash order; sort so the offered order is stable.
    let mut shield_sources = Vec::new();
    for shield in waiting_shields(state) {
        if let Some(chosen) = shield.chosen_damage_source {
            shield_sources.push(chosen.object_id);
        }
        if let Some(filter) = &shield.damage_source_filter {
            push_filter_specific_objects(filter, &mut shield_sources);
        }
    }
    shield_sources.sort_unstable();
    shield_sources.dedup();
    referred.extend(shield_sources);
    referred
}

/// Object targets of `ability` and all of its child branches (`sub_ability`,
/// `else_ability`, and `coin_branches`).
fn push_ability_object_targets(ability: &ResolvedAbility, out: &mut Vec<ObjectId>) {
    out.extend(targeting::object_targets(&ability.targets));
    for (_, child) in ability.child_links() {
        push_ability_object_targets(child, out);
    }
}

/// Specific objects named in a delayed trigger's waiting condition.
fn push_delayed_condition_objects(condition: &DelayedTriggerCondition, out: &mut Vec<ObjectId>) {
    match condition {
        DelayedTriggerCondition::WhenLeavesPlay { object_id } => out.push(*object_id),
        DelayedTriggerCondition::WhenDies { filter, .. }
        | DelayedTriggerCondition::WhenLeavesPlayFiltered { filter, .. }
        | DelayedTriggerCondition::WhenEntersBattlefield { filter, .. }
        | DelayedTriggerCondition::WhenDiesOrExiled { filter, .. } => {
            push_filter_specific_objects(filter, out);
        }
        DelayedTriggerCondition::WheneverEvent { trigger, .. } => {
            push_trigger_def_specific_objects(trigger, out);
        }
        DelayedTriggerCondition::WhenNextEvent {
            trigger,
            or_trigger,
            ..
        } => {
            push_trigger_def_specific_objects(trigger, out);
            if let Some(alt) = or_trigger {
                push_trigger_def_specific_objects(alt, out);
            }
        }
        DelayedTriggerCondition::AtNextPhase { .. }
        | DelayedTriggerCondition::AtNextPhaseForPlayer { .. }
        | DelayedTriggerCondition::AtBeginningOfAddedPhase { .. }
        | DelayedTriggerCondition::AtBeginningOfGrantedTurn { .. } => {}
    }
}

fn push_trigger_def_specific_objects(trigger: &TriggerDefinition, out: &mut Vec<ObjectId>) {
    for filter in [
        trigger.valid_card.as_ref(),
        trigger.valid_target.as_ref(),
        trigger.valid_source.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        push_filter_specific_objects(filter, out);
    }
    for clause in &trigger.zone_change_clauses {
        if let Some(filter) = &clause.valid_card {
            push_filter_specific_objects(filter, out);
        }
    }
}

/// Collect every `TargetFilter::SpecificObject { id }` nested inside `filter`
/// (e.g. a qualified chosen-source shield stored as
/// `And([SpecificObject { id }, HasColor { .. }])`).
fn push_filter_specific_objects(filter: &TargetFilter, out: &mut Vec<ObjectId>) {
    match filter {
        TargetFilter::SpecificObject { id } => out.push(*id),
        TargetFilter::And { filters } | TargetFilter::Or { filters } => {
            for inner in filters {
                push_filter_specific_objects(inner, out);
            }
        }
        TargetFilter::Not { filter } => push_filter_specific_objects(filter, out),
        TargetFilter::ChosenDamageSource {
            filter: Some(inner),
        } => push_filter_specific_objects(inner, out),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::zones::create_object;
    use crate::types::ability::{DelayedTriggerLifetime, FilterProp, TargetRef, TypedFilter};
    use crate::types::game_state::{DelayedTrigger, StackEntry, StackEntryKind};
    use crate::types::identifiers::CardId;
    use crate::types::mana::ManaColor;
    use crate::types::phase::Phase;
    use crate::types::player::PlayerId;
    use crate::types::replacements::ReplacementEvent;

    fn dummy_choose_ability(source_id: ObjectId) -> ResolvedAbility {
        ResolvedAbility::new(
            Effect::ChooseDamageSource {
                source_filter: TargetFilter::Any,
            },
            vec![],
            source_id,
            PlayerId(0),
        )
    }

    #[test]
    fn chosen_source_incarnation_uses_pending_lki_for_departed_object() {
        let mut state = GameState::new_two_player(42);
        let fanatic = create_object(
            &mut state,
            CardId(1),
            PlayerId(0),
            "Mogg Fanatic".to_string(),
            Zone::Graveyard,
        );
        // Simulate sacrifice: battlefield incarnation was 1, graveyard is 2.
        state.objects.get_mut(&fanatic).unwrap().incarnation = 2;

        let mut ability = ResolvedAbility::new(
            Effect::DealDamage {
                amount: crate::types::ability::QuantityExpr::Fixed { value: 1 },
                target: TargetFilter::Any,
                damage_source: None,
                excess: None,
            },
            vec![],
            fanatic,
            PlayerId(0),
        );
        ability.announced_source_incarnation = Some(1);
        state.stack.push_back(StackEntry {
            id: ObjectId(900),
            source_id: fanatic,
            controller: PlayerId(0),
            kind: StackEntryKind::ActivatedAbility {
                source_id: fanatic,
                ability: Box::new(ability),
            },
        });

        assert_eq!(
            chosen_source_incarnation(&state, fanatic),
            Some(ObjectIncarnationRef::of(fanatic, 1)),
            "departed source referred to by a stacked ability uses its pre-departure incarnation"
        );
    }

    #[test]
    fn qualified_waiting_shield_source_is_offered_and_preserves_incarnation() {
        let mut state = GameState::new_two_player(42);
        let chooser = create_object(
            &mut state,
            CardId(1),
            PlayerId(0),
            "Jade Monolith".to_string(),
            Zone::Battlefield,
        );
        let departed = create_object(
            &mut state,
            CardId(2),
            PlayerId(1),
            "Red Source".to_string(),
            Zone::Graveyard,
        );
        state.objects.get_mut(&departed).unwrap().color = vec![ManaColor::Red];
        state.objects.get_mut(&departed).unwrap().incarnation = 5;

        let unrelated = create_object(
            &mut state,
            CardId(3),
            PlayerId(1),
            "Unrelated".to_string(),
            Zone::Graveyard,
        );

        let qualifier =
            TargetFilter::Typed(
                TypedFilter::default().properties(vec![FilterProp::HasColor {
                    color: ManaColor::Red,
                }]),
            );
        let mut shield = ReplacementDefinition::new(ReplacementEvent::DamageDone)
            .damage_source_filter(TargetFilter::And {
                filters: vec![TargetFilter::SpecificObject { id: departed }, qualifier],
            });
        shield.chosen_damage_source = Some(ObjectIncarnationRef::of(departed, 4));
        state.pending_damage_replacements.push(shield);

        let ability = dummy_choose_ability(chooser);
        let options = damage_source_options(&state, &ability, &TargetFilter::Any);
        assert!(
            options.contains(&departed),
            "CR 609.7a: qualified chosen-source shield referent must be offered"
        );
        assert!(!options.contains(&unrelated));
        assert_eq!(
            chosen_source_incarnation(&state, departed),
            Some(ObjectIncarnationRef::of(departed, 4)),
            "waiting shield's chosen_damage_source incarnation is preserved"
        );
    }

    #[test]
    fn delayed_trigger_condition_object_is_offered() {
        let mut state = GameState::new_two_player(42);
        let chooser = create_object(
            &mut state,
            CardId(1),
            PlayerId(0),
            "Jade Monolith".to_string(),
            Zone::Battlefield,
        );
        let dt_source = create_object(
            &mut state,
            CardId(2),
            PlayerId(0),
            "Delayed Source".to_string(),
            Zone::Exile,
        );
        let cond_obj = create_object(
            &mut state,
            CardId(3),
            PlayerId(1),
            "Condition Object".to_string(),
            Zone::Exile,
        );
        let filtered_cond_obj = create_object(
            &mut state,
            CardId(4),
            PlayerId(1),
            "Filtered Condition Object".to_string(),
            Zone::Graveyard,
        );

        let noop = ResolvedAbility::new(Effect::NoOp, vec![], dt_source, PlayerId(0));
        state.delayed_triggers.push(DelayedTrigger::new(
            DelayedTriggerCondition::WhenLeavesPlay {
                object_id: cond_obj,
            },
            Box::new(noop.clone()),
            PlayerId(0),
            dt_source,
            true,
        ));
        state.delayed_triggers.push(DelayedTrigger::new(
            DelayedTriggerCondition::WhenDies {
                filter: TargetFilter::SpecificObject {
                    id: filtered_cond_obj,
                },
                lifetime: DelayedTriggerLifetime::ThisTurn,
            },
            Box::new(noop),
            PlayerId(0),
            dt_source,
            true,
        ));

        let ability = dummy_choose_ability(chooser);
        let options = damage_source_options(&state, &ability, &TargetFilter::Any);
        assert!(options.contains(&dt_source));
        assert!(
            options.contains(&cond_obj),
            "CR 609.7a: object named in WhenLeavesPlay delayed trigger condition must be offered"
        );
        assert!(
            options.contains(&filtered_cond_obj),
            "CR 609.7a: SpecificObject in WhenDies delayed trigger condition must be offered"
        );
    }

    #[test]
    fn else_ability_target_is_offered() {
        let mut state = GameState::new_two_player(42);
        let chooser = create_object(
            &mut state,
            CardId(1),
            PlayerId(0),
            "Jade Monolith".to_string(),
            Zone::Battlefield,
        );
        let stack_source = create_object(
            &mut state,
            CardId(2),
            PlayerId(0),
            "Branching Spell".to_string(),
            Zone::Stack,
        );
        let else_target = create_object(
            &mut state,
            CardId(3),
            PlayerId(1),
            "Else Branch Target".to_string(),
            Zone::Graveyard,
        );

        let else_branch = ResolvedAbility::new(
            Effect::NoOp,
            vec![TargetRef::Object(else_target)],
            stack_source,
            PlayerId(0),
        );
        let root = ResolvedAbility::new(Effect::NoOp, vec![], stack_source, PlayerId(0))
            .else_ability(else_branch);
        state.delayed_triggers.push(DelayedTrigger::new(
            DelayedTriggerCondition::AtNextPhase { phase: Phase::End },
            Box::new(root),
            PlayerId(0),
            stack_source,
            true,
        ));

        let ability = dummy_choose_ability(chooser);
        let options = damage_source_options(&state, &ability, &TargetFilter::Any);
        assert!(
            options.contains(&else_target),
            "CR 609.7a: object targeted in else_ability branch must be offered"
        );
    }
}
