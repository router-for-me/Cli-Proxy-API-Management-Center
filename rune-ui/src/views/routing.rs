//! Routing: strategy, credential pools, model aliases and exclusions, applied through
//! `routingApi.applyPlan` (non-atomic: applied / failed / unattempted are reported apart).
//!
//! The board loaded from the backend (`crate::api::routing::load_routing_board`) is kept as the
//! baseline for the session revision it came from. A save diffs the UI state against that
//! baseline into a [`RoutingPlan`] (strategy and weights, the only things a routing plan
//! writes) and hands both to [`crate::api::routing::apply_plan`]. Edits a routing plan cannot
//! write (enable/disable, aliases, exclusions, runtime-only credentials) are never silently
//! dropped: they are reported as unattempted with the reason.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use rune::shape::{LineCap, Shape};
use rune::{Color, Current, El, Tx, canvas_with, col, el, row, spacer, text};
use rune_kit::{Button, ButtonVariant, SegmentedControl, Switch, TextInput};

use crate::api::routing::{apply_plan, load_routing_board};
use crate::api::types::{RoutingApplyResult, RoutingBoard, RoutingPlan, RoutingStrategy};
use crate::state::{
    AppState, ApplyReport, ApplyStatus, Exclusion, ModelAlias, Pool, PoolMember, Route,
    RoutingState, Strategy, spawn_task,
};
use crate::theme::{Theme, Tone, icons, metrics, ty};
use crate::views::{badge, card, empty_state, legend_item, page};

/// Backend upper bound for a weight (`credentialweight.Max`). 0 excludes a member from
/// weighted routing; an absent weight runs as 1.
const MAX_WEIGHT: u32 = 1_000_000;
const DEFAULT_WEIGHT: u32 = 1;
const DISABLE_ALL_MODELS_RULE: &str = "*";
/// Suffix of the placeholder member id for a member with no weight slots (a keyless
/// `openai-compatibility` provider): shown so the pool is not empty, never written.
const KEYLESS_SUFFIX: &str = "#keyless";
/// Info tag on cards whose edits a routing plan cannot write yet.
const PREVIEW_ONLY: &str = "View / plan preview — backend save pending";

/* ------------------------------------------------------------------------------------------ */
/* Baseline (the board the UI state was loaded from)                                           */
/* ------------------------------------------------------------------------------------------ */

#[derive(Clone)]
struct Baseline {
    revision: u64,
    board: RoutingBoard,
    aliases: Vec<ModelAlias>,
    exclusions: Vec<Exclusion>,
}

static BASELINE: Mutex<Option<Baseline>> = Mutex::new(None);

fn baseline_for(revision: u64) -> Option<Baseline> {
    let guard = BASELINE.lock().ok()?;
    guard.as_ref().filter(|b| b.revision == revision).cloned()
}

fn store_baseline(baseline: Baseline) {
    if let Ok(mut guard) = BASELINE.lock() {
        *guard = Some(baseline);
    }
}

/// Drops the cached routing baseline (which contains provider API keys) on logout.
pub fn clear_cache() {
    if let Ok(mut guard) = BASELINE.lock() {
        *guard = None;
    }
}

/// Pool member ids of runtime-only credentials (no file to store a weight in).
fn locked_ids(revision: u64) -> BTreeSet<String> {
    let Ok(guard) = BASELINE.lock() else { return BTreeSet::new() };
    let Some(base) = guard.as_ref().filter(|b| b.revision == revision) else {
        return BTreeSet::new();
    };
    base.board
        .members
        .iter()
        .filter(|m| m.locked)
        .flat_map(|m| m.weights.iter().map(move |slot| slot_id(&m.key, slot.index)))
        .chain(base.board.members.iter().filter(|m| m.weights.is_empty()).map(|m| keyless_id(&m.key)))
        .collect()
}

fn slot_id(member_key: &str, index: usize) -> String {
    format!("{member_key}#{index}")
}

fn keyless_id(member_key: &str) -> String {
    format!("{member_key}{KEYLESS_SUFFIX}")
}

/// A placeholder row for a member without keys: weight 0, never serves, never written.
fn is_keyless(m: &PoolMember) -> bool {
    m.credential_id.ends_with(KEYLESS_SUFFIX)
}

/// Whether a member can take traffic at all (enabled and backed by a real key slot).
fn can_serve(m: &PoolMember) -> bool {
    m.enabled && !is_keyless(m)
}

fn to_api(strategy: Strategy) -> RoutingStrategy {
    match strategy {
        Strategy::RoundRobin => RoutingStrategy::RoundRobin,
        Strategy::WeightedRoundRobin => RoutingStrategy::WeightedRoundRobin,
        Strategy::FillFirst => RoutingStrategy::FillFirst,
    }
}

fn from_api(strategy: RoutingStrategy) -> Strategy {
    Strategy::from_config(strategy.as_str()).unwrap_or_default()
}

fn weight_value(weight: Option<i64>) -> u32 {
    weight.map_or(DEFAULT_WEIGHT, |w| w.clamp(0, MAX_WEIGHT as i64) as u32)
}

fn family_label(family: &str) -> String {
    match family {
        "openai-compatibility" => "OpenAI compatible".into(),
        "interactions" => "Gemini interactions".into(),
        "xai" => "xAI".into(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => "Unknown".into(),
            }
        }
    }
}

/// One pool per provider family, one member per weight slot, in board order.
fn pools_from_board(board: &RoutingBoard) -> Vec<Pool> {
    let mut pools: Vec<Pool> = Vec::new();
    for member in &board.members {
        let index = match pools.iter().position(|p| p.provider == member.family) {
            Some(i) => i,
            None => {
                pools.push(Pool {
                    name: family_label(&member.family),
                    provider: member.family.clone(),
                    members: Vec::new(),
                });
                pools.len() - 1
            }
        };
        if member.weights.is_empty() {
            // Keyless provider (e.g. an `openai-compatibility` entry with no API keys yet): a
            // locked placeholder keeps the pool visible instead of rendering it empty.
            pools[index].members.push(PoolMember {
                credential_id: keyless_id(&member.key),
                label: format!("{} · no API keys", member.name),
                weight: 0,
                enabled: !member.disabled,
            });
            continue;
        }
        let multi = member.weights.len() > 1;
        for slot in &member.weights {
            let extra = if multi { slot.label.as_str() } else { member.detail.as_str() };
            let label = if extra.is_empty() || extra == member.name {
                member.name.clone()
            } else {
                format!("{} · {}", member.name, extra)
            };
            pools[index].members.push(PoolMember {
                credential_id: slot_id(&member.key, slot.index),
                label,
                weight: weight_value(slot.weight),
                enabled: !member.disabled,
            });
        }
    }
    pools
}

fn exclusions_from_board(board: &RoutingBoard) -> Vec<Exclusion> {
    board
        .members
        .iter()
        .flat_map(|m| {
            m.excluded_models
                .iter()
                .filter(|p| p.as_str() != DISABLE_ALL_MODELS_RULE)
                .map(move |p| Exclusion { scope: format!("{} · {}", m.family, m.name), pattern: p.clone() })
        })
        .collect()
}

fn install_board(s: &mut AppState, revision: u64, board: RoutingBoard) {
    let r = &mut s.routing;
    r.strategy = from_api(board.settings.strategy);
    r.pools = pools_from_board(&board);
    r.exclusions = exclusions_from_board(&board);
    // Model aliases are not part of the routing board; nothing to load.
    r.aliases = Vec::new();
    r.selected_pool = match r.selected_pool {
        Some(i) if i < r.pools.len() => Some(i),
        _ if r.pools.is_empty() => None,
        _ => Some(0),
    };
    r.dirty = false;
    r.error = None;
    store_baseline(Baseline {
        revision,
        board,
        aliases: r.aliases.clone(),
        exclusions: r.exclusions.clone(),
    });
}

/* ------------------------------------------------------------------------------------------ */
/* Plan                                                                                         */
/* ------------------------------------------------------------------------------------------ */

/// What a save would send, plus the edits a routing plan cannot write (with reasons).
struct Draft {
    plan: RoutingPlan,
    not_writable: Vec<String>,
}

fn member_index(r: &RoutingState) -> BTreeMap<&str, &PoolMember> {
    r.pools
        .iter()
        .flat_map(|p| p.members.iter())
        .map(|m| (m.credential_id.as_str(), m))
        .collect()
}

fn build_draft(r: &RoutingState, base: &Baseline) -> Draft {
    let mut plan = RoutingPlan::default();
    let mut not_writable = Vec::new();
    if to_api(r.strategy) != base.board.settings.strategy {
        plan.settings.strategy = Some(to_api(r.strategy));
    }
    let current = member_index(r);
    for member in &base.board.members {
        let mut changed = false;
        let mut slots = Vec::with_capacity(member.weights.len());
        for slot in &member.weights {
            let id = slot_id(&member.key, slot.index);
            let Some(ui) = current.get(id.as_str()) else {
                slots.push(slot.weight);
                continue;
            };
            if ui.weight != weight_value(slot.weight) {
                changed = true;
                slots.push(Some(i64::from(ui.weight)));
            } else {
                slots.push(slot.weight);
            }
            if ui.enabled == member.disabled {
                not_writable.push(format!(
                    "{}: {} — enable/disable is not part of a routing plan; change it in Settings › Providers",
                    ui.label,
                    if ui.enabled { "enable" } else { "disable" }
                ));
            }
        }
        if !changed {
            continue;
        }
        if member.locked {
            not_writable.push(format!(
                "{}: weight — runtime-only credential, there is no file to store it in",
                member.name
            ));
        } else {
            plan.weights.insert(member.key.clone(), slots);
        }
    }
    for alias in r.aliases.iter().filter(|a| !base.aliases.contains(a)) {
        not_writable.push(format!(
            "Alias {} → {}: model aliases are not part of a routing plan",
            alias.from, alias.to
        ));
    }
    for alias in base.aliases.iter().filter(|a| !r.aliases.contains(a)) {
        not_writable.push(format!("Remove alias {} → {}: not part of a routing plan", alias.from, alias.to));
    }
    for rule in r.exclusions.iter().filter(|e| !base.exclusions.contains(e)) {
        not_writable.push(format!(
            "Exclude {} on {}: model exclusions are not part of a routing plan",
            rule.pattern, rule.scope
        ));
    }
    for rule in base.exclusions.iter().filter(|e| !r.exclusions.contains(e)) {
        not_writable.push(format!("Remove exclusion {} on {}: not part of a routing plan", rule.pattern, rule.scope));
    }
    Draft { plan, not_writable }
}

/// Human label for a plan target (`settings`, `config`, or a member key).
fn target_label(board: &RoutingBoard, plan: &RoutingPlan, key: &str) -> String {
    match key {
        "settings" => match plan.settings.strategy {
            Some(s) => format!("Strategy → {}", from_api(s).label()),
            None => "Routing settings".into(),
        },
        "config" => "Configuration patch".into(),
        _ => board
            .members
            .iter()
            .find(|m| m.key == key)
            .map(|m| format!("{} weight ({})", m.name, family_label(&m.family)))
            .unwrap_or_else(|| key.to_owned()),
    }
}

fn finish_apply(s: &mut AppState, revision: u64, plan: &RoutingPlan, result: RoutingApplyResult, not_writable: Vec<String>) {
    let Some(mut base) = baseline_for(revision) else {
        s.routing.apply = ApplyStatus::Idle;
        return;
    };
    // What was written is the new baseline, so a retry only resends what is still pending.
    for key in &result.applied {
        if key == "settings" {
            if let Some(strategy) = plan.settings.strategy {
                base.board.settings.strategy = strategy;
            }
        } else if let (Some(weights), Some(member)) =
            (plan.weights.get(key), base.board.members.iter_mut().find(|m| &m.key == key))
        {
            for (slot, weight) in member.weights.iter_mut().zip(weights) {
                slot.weight = *weight;
            }
        }
    }
    let report = ApplyReport {
        applied: result.applied.iter().map(|k| target_label(&base.board, plan, k)).collect(),
        failed: result
            .failed
            .iter()
            .map(|f| (target_label(&base.board, plan, &f.key), f.error.to_string()))
            .collect(),
        unattempted: result
            .unattempted
            .iter()
            .map(|k| target_label(&base.board, plan, k))
            .chain(not_writable)
            .collect(),
    };
    store_baseline(base.clone());
    let pending = build_draft(&s.routing, &base);
    s.routing.dirty = !pending.plan.is_empty() || !pending.not_writable.is_empty();
    let (tone, message) = if !report.failed.is_empty() {
        (Tone::Err, format!("Routing save stopped: {} applied, {} failed", report.applied.len(), report.failed.len()))
    } else if report.is_partial() {
        (Tone::Warn, format!("Routing saved with {} change(s) not applied", report.unattempted.len()))
    } else {
        (Tone::Ok, "Routing plan applied".to_owned())
    };
    s.toast(tone, message);
    s.routing.apply = ApplyStatus::Done(report);
}

/* ------------------------------------------------------------------------------------------ */
/* Actions                                                                                      */
/* ------------------------------------------------------------------------------------------ */

/// Fetches the live routing board (`GET /config` + `GET /credentials`) into `s.routing`.
/// Unsaved edits are replaced; answers from an older connection are dropped.
pub fn load_routing(s: &mut AppState) {
    if !s.session.connected() {
        s.routing.error = Some("Connect to a CLI Proxy API server to load routing.".into());
        return;
    }
    let Some(handle) = s.handle.clone() else { return };
    let revision = s.session.revision;
    let client = s.session.client.clone();
    s.routing.loading = true;
    s.routing.error = None;
    spawn_task(async move {
        let result = load_routing_board(&client).await;
        handle.update_if(move |s, _| {
            if !s.session.is_current(revision) {
                return false;
            }
            s.routing.loading = false;
            match result {
                Ok(board) => install_board(s, revision, board),
                Err(e) if e.is_stale() => {}
                Err(e) => s.routing.error = Some(e.to_string()),
            }
            true
        });
    });
}

fn reload(s: &mut AppState) {
    if s.routing.dirty {
        s.toast(Tone::Warn, "Discarded unsaved routing edits");
    }
    s.routing.apply = ApplyStatus::Idle;
    load_routing(s);
}

/// Throws away local edits and restores the loaded board without a network round trip.
fn reset_local_edits(s: &mut AppState) {
    if s.routing.apply == ApplyStatus::Applying {
        return;
    }
    let revision = s.session.revision;
    match baseline_for(revision) {
        Some(base) => {
            install_board(s, revision, base.board);
            s.routing.apply = ApplyStatus::Idle;
            s.toast(Tone::Info, "Local routing edits reset");
        }
        None => reload(s),
    }
}

/// The pending draft against the loaded baseline (`None` before a board is loaded).
fn pending_draft(s: &AppState) -> Option<Draft> {
    baseline_for(s.session.revision).map(|base| build_draft(&s.routing, &base))
}

fn apply_routing_plan(s: &mut AppState) {
    if s.routing.apply == ApplyStatus::Applying || s.routing.loading {
        return;
    }
    let revision = s.session.revision;
    let Some(base) = baseline_for(revision) else {
        s.toast(Tone::Warn, "Reload the routing board before applying");
        return;
    };
    let Draft { plan, not_writable } = build_draft(&s.routing, &base);
    if plan.is_empty() {
        // Nothing the backend can take; still say exactly what was not sent.
        s.routing.dirty = !not_writable.is_empty();
        s.routing.apply = ApplyStatus::Done(ApplyReport { unattempted: not_writable, ..Default::default() });
        return;
    }
    let Some(handle) = s.handle.clone() else { return };
    let client = s.session.client.clone();
    s.routing.apply = ApplyStatus::Applying;
    spawn_task(async move {
        let result = apply_plan(&client, &base.board, &plan).await;
        handle.update_if(move |s, _| {
            if !s.session.is_current(revision) {
                return false;
            }
            finish_apply(s, revision, &plan, result, not_writable);
            true
        });
    });
}

fn add_alias(s: &mut AppState) {
    if s.routing.apply == ApplyStatus::Applying {
        return;
    }
    let r = &mut s.routing;
    let from = r.new_alias_from.text.trim().to_owned();
    let to = r.new_alias_to.text.trim().to_owned();
    let provider = r.new_alias_provider.text.trim().to_owned();
    if from.is_empty() || to.is_empty() {
        s.toast(Tone::Warn, "An alias needs both a requested model and a target model");
        return;
    }
    if r.aliases.iter().any(|a| a.from.eq_ignore_ascii_case(&from) && a.provider.eq_ignore_ascii_case(&provider)) {
        s.toast(Tone::Warn, format!("{from} already has an alias for this provider"));
        return;
    }
    r.aliases.push(ModelAlias { from, to, provider });
    r.new_alias_from = rune::TextEdit::new("");
    r.new_alias_to = rune::TextEdit::new("");
    r.new_alias_provider = rune::TextEdit::new("");
    r.dirty = true;
}

fn add_exclusion(s: &mut AppState) {
    if s.routing.apply == ApplyStatus::Applying {
        return;
    }
    let r = &mut s.routing;
    let scope = r.new_excl_scope.text.trim().to_owned();
    let pattern = r.new_excl_pattern.text.trim().to_owned();
    if scope.is_empty() || pattern.is_empty() {
        s.toast(Tone::Warn, "An exclusion needs a scope and a model pattern");
        return;
    }
    let rule = Exclusion { scope, pattern };
    if r.exclusions.contains(&rule) {
        s.toast(Tone::Warn, "That exclusion already exists");
        return;
    }
    r.exclusions.push(rule);
    r.new_excl_scope = rune::TextEdit::new("");
    r.new_excl_pattern = rune::TextEdit::new("");
    r.dirty = true;
}

fn step_weight(s: &mut AppState, pool: usize, member: usize, delta: i64) {
    if s.routing.apply == ApplyStatus::Applying {
        return;
    }
    if let Some(m) = s.routing.pools.get_mut(pool).and_then(|p| p.members.get_mut(member)).filter(|m| !is_keyless(m)) {
        let next = (i64::from(m.weight) + delta).clamp(0, i64::from(MAX_WEIGHT)) as u32;
        if next != m.weight {
            m.weight = next;
            s.routing.dirty = true;
        }
    }
}

/* ------------------------------------------------------------------------------------------ */
/* Shares                                                                                       */
/* ------------------------------------------------------------------------------------------ */

/// Each member's share of traffic under `strategy` (0..=1, summing to 1 when anything serves).
/// Round robin splits evenly; weighted splits by weight (0 opts out); fill first sends
/// everything to the first enabled member and holds the rest in reserve.
fn shares(pool: &Pool, strategy: Strategy) -> Vec<f32> {
    let n = pool.members.len();
    let mut out = vec![0.0; n];
    match strategy {
        Strategy::RoundRobin => {
            let live = pool.members.iter().filter(|m| can_serve(m)).count();
            for (i, m) in pool.members.iter().enumerate() {
                if can_serve(m) && live > 0 {
                    out[i] = 1.0 / live as f32;
                }
            }
        }
        Strategy::WeightedRoundRobin => {
            let total: u64 = pool.members.iter().filter(|m| can_serve(m)).map(|m| u64::from(m.weight)).sum();
            for (i, m) in pool.members.iter().enumerate() {
                if can_serve(m) && total > 0 {
                    out[i] = (f64::from(m.weight) / total as f64) as f32;
                }
            }
        }
        Strategy::FillFirst => {
            if let Some(i) = pool.members.iter().position(can_serve) {
                out[i] = 1.0;
            }
        }
    }
    out
}

fn pct(share: f32) -> String {
    let p = share * 100.0;
    if p > 0.0 && p < 1.0 { "<1%".into() } else { format!("{:.0}%", p) }
}

fn series(t: &Theme, i: usize) -> Color {
    t.p.chart.series[i % t.p.chart.series.len()]
}

/* ------------------------------------------------------------------------------------------ */
/* View                                                                                         */
/* ------------------------------------------------------------------------------------------ */

pub fn view(s: &AppState, _cx: &mut rune::Cx<AppState>, t: &Theme, _layer: &mut Vec<El>) -> El {
    let r = &s.routing;
    let body = col()
        .w_full()
        .gap(metrics::GAP)
        .children(status_banners(s, t))
        .children(main_sections(s, t));
    let _ = r;
    page(t, "routing", Route::Routing.title(), Route::Routing.subtitle(), Some(toolbar(s, t)), body)
}

fn toolbar(s: &AppState, t: &Theme) -> El {
    let r = &s.routing;
    let strategies = Strategy::ALL.map(Strategy::label);
    let applying = r.apply == ApplyStatus::Applying;
    // Dirty, but nothing a routing plan can write: offer a reset instead of a dead-end apply.
    let local_only = r.dirty && pending_draft(s).is_some_and(|d| d.plan.is_empty());
    let mut strategy = SegmentedControl::new(&strategies, Some(r.strategy.index()))
        .fit()
        .label("Strategy");
    if applying {
        for i in 0..strategies.len() {
            strategy = strategy.segment_state(i, rune_kit::State::Disabled);
        }
    }
    let mut bar = row().gap(8.0).center_y().child(
        strategy
            .on_pick(|s: &mut AppState, i, _: &mut Tx| {
                if s.routing.apply == ApplyStatus::Applying {
                    return;
                }
                let next = Strategy::ALL[i.min(Strategy::ALL.len() - 1)];
                if s.routing.strategy != next {
                    s.routing.strategy = next;
                    s.routing.dirty = true;
                }
            })
            .build(&t.k)
            .key("routing-strategy"),
    );
    bar = bar.child(
        Button::new(if r.loading { "Loading…" } else { "Reload" })
            .icon(&icons::REFRESH)
            .variant(ButtonVariant::Outline)
            .disabled(r.loading || applying)
            .on_press(reload)
            .build(&t.k)
            .key("routing-reload"),
    );
    if r.dirty {
        let tag = if local_only {
            badge(t, "Local only", Tone::Info)
                .help("These edits are a preview: a routing plan cannot write them yet")
        } else {
            badge(t, "Unsaved", Tone::Warn)
        };
        bar = bar.child(tag.key("routing-dirty")).child(
            Button::new("Reset local edits")
                .variant(ButtonVariant::Ghost)
                .disabled(applying || r.loading)
                .help("Discard local edits and restore the loaded routing board")
                .on_press(reset_local_edits)
                .build(&t.k)
                .key("routing-reset"),
        );
    }
    bar.child(
        Button::new(if applying { "Applying…" } else if r.dirty { "Apply plan •" } else { "Apply plan" })
            .variant(if applying { ButtonVariant::Loading } else { ButtonVariant::Contrast })
            .disabled(!r.dirty || applying || r.loading)
            .on_press(apply_routing_plan)
            .build(&t.k)
            .key("routing-apply"),
    )
}

fn status_banners(s: &AppState, t: &Theme) -> Vec<El> {
    let r = &s.routing;
    let mut out = Vec::new();
    if let Some(error) = &r.error {
        let st = t.p.err;
        out.push(
            row()
                .key("routing-error")
                .w_full()
                .padding(12.0)
                .gap(10.0)
                .center_y()
                .radius(metrics::CARD_RADIUS)
                .fill(st.bg)
                .border(metrics::BORDER, st.border)
                .role("alert")
                .child(text("Routing board unavailable").font(ty::LABEL).color(st.fg))
                .child(text(error.clone()).font(ty::SMALL).color(t.p.text).wrap().grow(1.0).min_w(0.0))
                .child(
                    Button::new("Retry")
                        .variant(ButtonVariant::Outline)
                        .disabled(r.loading)
                        .on_press(load_routing)
                        .build(&t.k)
                        .key("routing-error-retry"),
                ),
        );
    }
    if let ApplyStatus::Done(report) = &r.apply {
        out.push(apply_report(report, t));
    }
    out
}

fn apply_report(report: &ApplyReport, t: &Theme) -> El {
    let p = &t.p;
    let (tone, title) = if !report.failed.is_empty() {
        (Tone::Err, "Routing save stopped part-way")
    } else if !report.unattempted.is_empty() {
        (Tone::Warn, if report.applied.is_empty() { "Nothing was applied" } else { "Partially applied" })
    } else {
        (Tone::Ok, "All changes applied")
    };
    let st = p.tone(tone);
    let header = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(el().size(8.0, 8.0).radius(4.0).fill(st.fg).a11y_hidden())
        .child(text(title).font(ty::TITLE).color(st.fg))
        .child(badge(t, format!("{} applied", report.applied.len()), Tone::Ok))
        .child(badge(
            t,
            format!("{} failed", report.failed.len()),
            if report.failed.is_empty() { Tone::Neutral } else { Tone::Err },
        ))
        .child(badge(
            t,
            format!("{} unattempted", report.unattempted.len()),
            if report.unattempted.is_empty() { Tone::Neutral } else { Tone::Warn },
        ))
        .child(spacer())
        .child(
            Button::new("Dismiss")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppState| s.routing.apply = ApplyStatus::Idle)
                .build(&t.k)
                .key("routing-report-dismiss"),
        );
    let applied = report_section(
        t,
        "routing-report-applied",
        Tone::Ok,
        "Applied",
        "Written to the backend.",
        report.applied.iter().map(|a| (a.clone(), None)).collect(),
    );
    let failed = report_section(
        t,
        "routing-report-failed",
        Tone::Err,
        "Failed",
        "The write that stopped the save.",
        report.failed.iter().map(|(k, e)| (k.clone(), Some(e.clone()))).collect(),
    );
    let unattempted = report_section(
        t,
        "routing-report-unattempted",
        Tone::Warn,
        "Unattempted",
        "Not sent: skipped after a failure, or not writable by a routing plan.",
        report.unattempted.iter().map(|u| (u.clone(), None)).collect(),
    );
    col()
        .key("routing-apply-report")
        .w_full()
        .padding(14.0)
        .gap(12.0)
        .radius(metrics::CARD_RADIUS)
        .fill(p.surface)
        .border(metrics::BORDER, st.border)
        .role("status")
        .label(format!(
            "{title}: {} applied, {} failed, {} unattempted",
            report.applied.len(),
            report.failed.len(),
            report.unattempted.len()
        ))
        .child(header)
        .child(
            text("Routing saves are not atomic: credential writes go out one by one, then one configuration patch.")
                .font(ty::SMALL)
                .color(p.text_muted)
                .wrap(),
        )
        .child(
            row()
                .w_full()
                .gap(10.0)
                .auto_fit_columns(220.0)
                .child(applied)
                .child(failed)
                .child(unattempted),
        )
}

fn report_section(t: &Theme, key: &str, tone: Tone, title: &str, hint: &str, items: Vec<(String, Option<String>)>) -> El {
    let p = &t.p;
    let st = p.tone(tone);
    let mut c = col()
        .key(key.to_owned())
        .min_w(0.0)
        .padding(10.0)
        .gap(6.0)
        .radius(metrics::CONTROL_RADIUS)
        .fill(st.bg)
        .border(metrics::BORDER, st.border)
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(text(title.to_owned()).font(ty::LABEL).color(st.fg))
                .child(text(items.len().to_string()).font(ty::NUM).color(st.fg)),
        )
        .child(text(hint.to_owned()).font(ty::SMALL).color(p.text_faint).wrap());
    if items.is_empty() {
        c = c.child(text("None").font(ty::SMALL).color(p.text_faint));
    }
    for (label, detail) in items {
        let mut item = col()
            .w_full()
            .gap(2.0)
            .child(text(label).font(ty::SMALL).color(p.text).wrap());
        if let Some(detail) = detail {
            item = item.child(text(detail).font(ty::MONO_SMALL).color(st.fg).wrap());
        }
        c = c.child(item);
    }
    c
}

fn main_sections(s: &AppState, t: &Theme) -> Vec<El> {
    let r = &s.routing;
    if r.pools.is_empty() {
        let mut empty = card(t, Some("Credential pools")).key("routing-pools");
        if r.loading {
            empty = empty.child(empty_state(t, "Loading routing board…", "Reading configuration and credentials."));
        } else {
            empty = empty
                .child(empty_state(
                    t,
                    "No pools loaded",
                    "Load the live routing board to see providers, credentials and weights.",
                ))
                .child(
                    row().w_full().justify_center().child(
                        Button::new("Load routing board")
                            .icon(&icons::REFRESH)
                            .variant(ButtonVariant::Contrast)
                            .on_press(load_routing)
                            .build(&t.k)
                            .key("routing-load"),
                    ),
                );
        }
        return vec![empty, aliases_and_exclusions(r, t)];
    }
    let selected = r.selected_pool.unwrap_or(0).min(r.pools.len() - 1);
    let locked = locked_ids(s.session.revision);
    vec![
        pipeline(r, selected, t),
        pool_editor(r, selected, &locked, t),
        aliases_and_exclusions(r, t),
    ]
}

/* ---------------------------------------- Pipeline ---------------------------------------- */

fn node(t: &Theme, key: &str, caption: &str) -> El {
    col()
        .key(key.to_owned())
        .min_w(0.0)
        .padding(12.0)
        .gap(6.0)
        .radius(metrics::CARD_RADIUS)
        .fill(t.p.raised)
        .border(metrics::BORDER, t.p.border)
        .child(text(caption.to_owned()).font(ty::SECTION).color(t.p.text_faint))
}

fn connector(t: &Theme, key: &str) -> El {
    let c = t.p.text_faint;
    canvas_with(move |[w, h], _| {
        let y = h * 0.5;
        let head = 6.0_f32.min(w * 0.3);
        Shape::new()
            .line([2.0, y], [w - head - 1.0, y], 1.5, LineCap::Round, c)
            .fill(vec![[w - head - 2.0, y - head * 0.8], [w - 1.0, y], [w - head - 2.0, y + head * 0.8]], c)
    })
    .key(key.to_owned())
    .w(44.0)
    .h(24.0)
    .self_center()
    .a11y_hidden()
}

fn pipeline(r: &RoutingState, selected: usize, t: &Theme) -> El {
    let p = &t.p;
    let pool = &r.pools[selected];
    let share = shares(pool, r.strategy);
    let enabled = pool.members.iter().filter(|m| m.enabled).count();
    let serving: Vec<(usize, f32)> = share.iter().copied().enumerate().filter(|(_, s)| *s > 0.0).collect();

    let incoming = node(t, "routing-node-in", "INCOMING")
        .w(200.0)
        .child(text(format!("{} models", pool.name)).font(ty::BODY_MEDIUM).color(p.text).truncate())
        .child(row().gap(6.0).child(badge(t, pool.provider.clone(), Tone::Info)))
        .child(
            text(format!("{} credential slot{}", pool.members.len(), if pool.members.len() == 1 { "" } else { "s" }))
                .font(ty::SMALL)
                .color(p.text_muted),
        );

    // Weight distribution bar: one rounded segment per serving member, sized by share.
    let segments: Vec<(f32, Color)> = serving.iter().map(|(i, s)| (*s, series(t, *i))).collect();
    let track = p.chart.grid;
    let bar = canvas_with(move |[w, h], _| {
        let mut shape = Shape::new().rounded_rect([0.0, 0.0, w, h], h * 0.5, track);
        let gap = 2.0;
        let mut x = 0.0;
        let last = segments.len().saturating_sub(1);
        for (i, (share, color)) in segments.iter().enumerate() {
            // The last segment runs flush to the end of the track (no trailing gap).
            let seg = if i == last { (w - x).max(0.0) } else { (w * share - gap).max(2.0).min(w - x) };
            if seg > 0.0 {
                shape = shape.rounded_rect([x, 0.0, seg, h], 3.0_f32.min(h * 0.5), *color);
            }
            x += w * share;
        }
        shape
    })
    .key("routing-share-bar")
    .w_full()
    .h(12.0)
    .label(format!(
        "Traffic share: {}",
        serving
            .iter()
            .map(|(i, s)| format!("{} {}", pool.members[*i].label, pct(*s)))
            .collect::<Vec<_>>()
            .join(", ")
    ));

    let mut legend = row().w_full().gap(10.0).flex_wrap();
    for (i, s) in &serving {
        legend = legend.child(legend_item(t, series(t, *i), &format!("{} · {}", pool.members[*i].label, pct(*s))));
    }
    let strategy_note = match r.strategy {
        Strategy::RoundRobin => "Requests rotate evenly across enabled members.",
        Strategy::WeightedRoundRobin => "Requests rotate in proportion to each member's weight; weight 0 opts out.",
        Strategy::FillFirst => "The first enabled member takes all traffic until it is exhausted.",
    };
    let mut center = node(t, "routing-node-pool", "PRIMARY POOL")
        .grow(1.0)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(text(pool.name.clone()).font(ty::BODY_MEDIUM).color(p.text).truncate().shrink())
                .child(badge(t, r.strategy.label(), Tone::Neutral)),
        );
    center = if serving.is_empty() {
        center.child(text("No member can serve traffic: enable a member or give one a weight.").font(ty::SMALL).color(p.err.fg).wrap())
    } else {
        center.child(bar).child(legend)
    };
    center = center.child(text(strategy_note).font(ty::SMALL).color(p.text_faint).wrap());

    let disabled: Vec<&PoolMember> = pool.members.iter().filter(|m| !m.enabled).collect();
    let reserve: Vec<&PoolMember> = pool
        .members
        .iter()
        .zip(&share)
        .filter(|(m, s)| m.enabled && **s <= 0.0)
        .map(|(m, _)| m)
        .collect();
    let mut failover = node(t, "routing-node-failover", "FAILOVER")
        .w(240.0)
        .child(
            row()
                .gap(6.0)
                .flex_wrap()
                .child(badge(t, format!("{} reserve", reserve.len()), if reserve.is_empty() { Tone::Neutral } else { Tone::Info }))
                .child(badge(t, format!("{} disabled", disabled.len()), if disabled.is_empty() { Tone::Neutral } else { Tone::Warn })),
        );
    // Name on the left (truncating), a compact state badge pinned right.
    let standby_row = |label: &str, state: &str, tone: Tone, ink: Color| {
        row()
            .w_full()
            .gap(6.0)
            .center_y()
            .child(text(label.to_owned()).font(ty::SMALL).color(ink).truncate().grow(1.0).min_w(0.0))
            .child(badge(t, state.to_owned(), tone))
    };
    for m in reserve.iter().take(3) {
        let state = if is_keyless(m) {
            "no keys"
        } else if r.strategy == Strategy::FillFirst {
            "next in line"
        } else {
            "weight 0"
        };
        failover = failover.child(standby_row(&m.label, state, Tone::Info, p.text_muted));
    }
    for m in disabled.iter().take(3) {
        failover = failover.child(standby_row(&m.label, "disabled", Tone::Neutral, p.text_faint));
    }
    if reserve.len() + disabled.len() > 6 {
        failover = failover.child(text(format!("+{} more", reserve.len() + disabled.len() - 6)).font(ty::SMALL).color(p.text_faint));
    }
    if reserve.is_empty() && disabled.is_empty() {
        failover = failover.child(
            text(if enabled > 1 { "Every member is in rotation." } else { "No standby members." })
                .font(ty::SMALL)
                .color(p.text_faint)
                .wrap(),
        );
    }

    card(t, Some("Dispatch pipeline"))
        .key("routing-pipeline")
        .child(
            row()
                .w_full()
                .gap(4.0)
                .items_center()
                .child(incoming)
                .child(connector(t, "routing-arrow-in"))
                .child(center)
                .child(connector(t, "routing-arrow-out"))
                .child(failover),
        )
}

/* ---------------------------------------- Pool editor ------------------------------------- */

fn pool_editor(r: &RoutingState, selected: usize, locked: &BTreeSet<String>, t: &Theme) -> El {
    let p = &t.p;
    let mut list = col().key("routing-pool-list").w(220.0).gap(2.0).role("listbox").label("Pools");
    for (i, pool) in r.pools.iter().enumerate() {
        let active = i == selected;
        let live = pool.members.iter().filter(|m| m.enabled).count();
        let mut item = row()
            .key(format!("routing-pool-{i}"))
            .w_full()
            .h(36.0)
            .px(10.0)
            .gap(8.0)
            .center_y()
            .radius(metrics::CONTROL_RADIUS)
            .role("option")
            .label(format!("{} pool, {live} of {} enabled", pool.name, pool.members.len()))
            .focusable(true)
            .hover(p.hover)
            .press(p.press)
            .on_press(move |s: &mut AppState| s.routing.selected_pool = Some(i))
            .child(el().size(6.0, 6.0).radius(3.0).fill(if live > 0 { p.ok.fg } else { p.text_faint }).a11y_hidden())
            .child(text(pool.name.clone()).font(ty::BODY_MEDIUM).color(if active { p.text } else { p.text_muted }).truncate().grow(1.0).min_w(0.0))
            .child(text(format!("{live}/{}", pool.members.len())).font(ty::NUM).color(p.text_faint));
        if active {
            item = item.fill(p.raised).border(metrics::BORDER, p.border).current(Current::Location);
        }
        list = list.child(item);
    }

    let pool = &r.pools[selected];
    let share = shares(pool, r.strategy);
    let weighted = r.strategy == Strategy::WeightedRoundRobin;
    let applying = r.apply == ApplyStatus::Applying;
    let mut members = col().key("routing-members").grow(1.0).min_w(0.0).gap(0.0);
    members = members.child(
        row()
            .w_full()
            .pb(8.0)
            .gap(8.0)
            .center_y()
            .child(text(format!("{} members", pool.name)).font(ty::LABEL).color(p.text).grow(1.0).min_w(0.0).truncate())
            .child(
                text(if weighted { "Weights drive the split" } else { "Weights apply under the Weighted strategy" })
                    .font(ty::SMALL)
                    .color(p.text_faint),
            ),
    );
    for (mi, m) in pool.members.iter().enumerate() {
        let pi = selected;
        let is_locked = locked.contains(&m.credential_id);
        let keyless = is_keyless(m);
        let mut label_row = row()
            .grow(1.0)
            .min_w(0.0)
            .gap(8.0)
            .center_y()
            .child(
                Switch::new(m.enabled)
                    .label(format!("{} enabled", m.label))
                    .hide_label()
                    .disabled(applying || keyless)
                    .on_toggle(move |s: &mut AppState| {
                        if s.routing.apply == ApplyStatus::Applying {
                            return;
                        }
                        if let Some(m) = s.routing.pools.get_mut(pi).and_then(|p| p.members.get_mut(mi)).filter(|m| !is_keyless(m)) {
                            m.enabled = !m.enabled;
                            s.routing.dirty = true;
                        }
                    })
                    .build(&t.k)
                    .key(format!("routing-member-{pi}-{mi}-switch")),
            )
            .child(text(m.label.clone()).font(ty::BODY).color(if m.enabled { p.text } else { p.text_faint }).truncate().shrink().min_w(0.0));
        if keyless {
            label_row = label_row
                .child(badge(t, "no keys", Tone::Neutral).help("This provider has no API keys yet; add one in Settings › Providers"));
        } else if is_locked {
            label_row = label_row.child(badge(t, "runtime", Tone::Neutral).help("Runtime-only credential: its weight cannot be stored"));
        }
        let s_share = share.get(mi).copied().unwrap_or(0.0);
        let color = series(t, mi);
        let share_bar = el()
            .w(90.0)
            .h(6.0)
            .radius(3.0)
            .fill(p.chart.grid)
            .child(el().h_full().w_frac(s_share.clamp(0.0, 1.0)).radius(3.0).fill(color))
            .a11y_hidden();
        let stepper = row()
            .gap(2.0)
            .center_y()
            .child(
                Button::new("−")
                    .variant(ButtonVariant::Ghost)
                    .disabled(applying || is_locked || m.weight == 0)
                    .on_press(move |s: &mut AppState| step_weight(s, pi, mi, -1))
                    .build(&t.k)
                    .label(format!("Decrease weight of {}", m.label))
                    .key(format!("routing-member-{pi}-{mi}-dec")),
            )
            .child(
                text(m.weight.to_string())
                    .font(ty::NUM)
                    .color(if m.weight == 0 { p.text_faint } else { p.text })
                    .w(44.0)
                    .align(rune::Align::Center)
                    .label(format!("Weight {}", m.weight)),
            )
            .child(
                Button::new("+")
                    .variant(ButtonVariant::Ghost)
                    .disabled(applying || is_locked || m.weight >= MAX_WEIGHT)
                    .on_press(move |s: &mut AppState| step_weight(s, pi, mi, 1))
                    .build(&t.k)
                    .label(format!("Increase weight of {}", m.label))
                    .key(format!("routing-member-{pi}-{mi}-inc")),
            );
        members = members.child(
            row()
                .key(format!("routing-member-{pi}-{mi}"))
                .w_full()
                .py(6.0)
                .gap(12.0)
                .center_y()
                .border_sides([metrics::BORDER, 0.0, 0.0, 0.0], p.divider)
                .child(label_row)
                .child(stepper)
                .child(share_bar)
                .child(text(pct(s_share)).font(ty::NUM).color(p.text_muted).w(40.0).align(rune::Align::End)),
        );
    }

    card(t, Some("Pools & credential weights")).key("routing-pools").child(
        row()
            .w_full()
            .gap(16.0)
            .items_start()
            .child(list)
            .child(members),
    )
}

/* -------------------------------------- Aliases / exclusions ------------------------------ */

fn aliases_and_exclusions(r: &RoutingState, t: &Theme) -> El {
    row()
        .key("routing-bottom")
        .w_full()
        .gap(metrics::GAP)
        .auto_fit_columns(360.0)
        .child(aliases_card(r, t))
        .child(exclusions_card(r, t))
}

fn table_header(t: &Theme, cols: &[(&str, f32)]) -> El {
    let mut h = row().w_full().pb(6.0).gap(8.0).border_sides([0.0, 0.0, metrics::BORDER, 0.0], t.p.divider);
    for (label, grow) in cols {
        let cell = text((*label).to_owned()).font(ty::CAPTION).color(t.p.text_faint);
        h = h.child(if *grow > 0.0 { cell.grow(*grow).min_w(0.0) } else { cell.w(-grow) });
    }
    h
}

/// The "preview only" tag on cards whose edits a routing plan cannot write.
fn preview_tag(t: &Theme, key: &str) -> El {
    row()
        .key(key.to_owned())
        .w_full()
        .gap(6.0)
        .center_y()
        .child(badge(t, PREVIEW_ONLY, Tone::Info))
        .child(
            text("Edits here stay local; Reset local edits discards them.")
                .font(ty::SMALL)
                .color(t.p.text_faint)
                .truncate()
                .min_w(0.0)
                .shrink(),
        )
}

/// A text input that shares a row's free width (min `min` points).
fn grow_input(input: El, min: f32) -> El {
    row().grow(1.0).min_w(min).child(input)
}

fn aliases_card(r: &RoutingState, t: &Theme) -> El {
    let p = &t.p;
    let applying = r.apply == ApplyStatus::Applying;
    let mut c = card(t, Some("Model aliases"))
        .key("routing-aliases")
        .min_w(0.0)
        .child(preview_tag(t, "routing-aliases-preview"));
    if r.aliases.is_empty() {
        c = c.child(empty_state(t, "No aliases", "Map a requested model name to an upstream model."));
    } else {
        c = c.child(table_header(t, &[("Requested", 1.0), ("Upstream", 1.0), ("Provider", -96.0), ("", -28.0)]));
        for (i, a) in r.aliases.iter().enumerate() {
            c = c.child(
                row()
                    .key(format!("routing-alias-{i}"))
                    .w_full()
                    .py(4.0)
                    .gap(8.0)
                    .center_y()
                    .child(text(a.from.clone()).font(ty::MONO).color(p.text).truncate().grow(1.0).min_w(0.0))
                    .child(text(format!("→ {}", a.to)).font(ty::MONO).color(p.text_muted).truncate().grow(1.0).min_w(0.0))
                    .child(
                        row().w(96.0).child(if a.provider.is_empty() {
                            badge(t, "any", Tone::Neutral)
                        } else {
                            badge(t, a.provider.clone(), Tone::Info)
                        }),
                    )
                    .child(
                        rune_kit::IconButton::new(&icons::CLOSE)
                            .label(format!("Remove alias {}", a.from))
                            .disabled(applying)
                            .on_press(move |s: &mut AppState| {
                                if s.routing.apply != ApplyStatus::Applying && i < s.routing.aliases.len() {
                                    s.routing.aliases.remove(i);
                                    s.routing.dirty = true;
                                }
                            })
                            .build(&t.k)
                            .key(format!("routing-alias-{i}-remove")),
                    ),
            );
        }
    }
    c.child(
        row()
            .key("routing-alias-form")
            .w_full()
            .gap(8.0)
            .center_y()
            .flex_wrap()
            .child(grow_input(
                TextInput::new(&r.new_alias_from)
                    .label("Requested model")
                    .placeholder("gpt-4o")
                    .width(None)
                    .disabled(applying)
                    .on_edit(|s: &mut AppState| &mut s.routing.new_alias_from)
                    .on_submit(|s: &mut AppState, _: &mut Tx| add_alias(s))
                    .build(&t.k)
                    .key("routing-alias-from"),
                96.0,
            ))
            .child(grow_input(
                TextInput::new(&r.new_alias_to)
                    .label("Upstream model")
                    .placeholder("claude-sonnet-4")
                    .width(None)
                    .disabled(applying)
                    .on_edit(|s: &mut AppState| &mut s.routing.new_alias_to)
                    .on_submit(|s: &mut AppState, _: &mut Tx| add_alias(s))
                    .build(&t.k)
                    .key("routing-alias-to"),
                96.0,
            ))
            .child(
                TextInput::new(&r.new_alias_provider)
                    .label("Provider")
                    .placeholder("any")
                    .width(Some(80.0))
                    .disabled(applying)
                    .on_edit(|s: &mut AppState| &mut s.routing.new_alias_provider)
                    .on_submit(|s: &mut AppState, _: &mut Tx| add_alias(s))
                    .build(&t.k)
                    .key("routing-alias-provider"),
            )
            .child(
                Button::new("Add")
                    .icon(&icons::PLUS)
                    .variant(ButtonVariant::Outline)
                    .disabled(applying || r.new_alias_from.text.trim().is_empty() || r.new_alias_to.text.trim().is_empty())
                    .on_press(add_alias)
                    .build(&t.k)
                    .label("Add alias")
                    .key("routing-alias-add"),
            ),
    )
}

fn exclusions_card(r: &RoutingState, t: &Theme) -> El {
    let p = &t.p;
    let applying = r.apply == ApplyStatus::Applying;
    let mut c = card(t, Some("Model exclusions"))
        .key("routing-exclusions")
        .min_w(0.0)
        .child(preview_tag(t, "routing-exclusions-preview"));
    if r.exclusions.is_empty() {
        c = c.child(empty_state(t, "No exclusions", "Hide models from a provider or credential with a pattern."));
    } else {
        c = c.child(table_header(t, &[("Scope", 1.0), ("Pattern", 1.0), ("", -28.0)]));
        for (i, e) in r.exclusions.iter().enumerate() {
            c = c.child(
                row()
                    .key(format!("routing-excl-{i}"))
                    .w_full()
                    .py(4.0)
                    .gap(8.0)
                    .center_y()
                    .child(text(e.scope.clone()).font(ty::BODY).color(p.text).truncate().grow(1.0).min_w(0.0))
                    .child(text(e.pattern.clone()).font(ty::MONO).color(p.text_muted).truncate().grow(1.0).min_w(0.0))
                    .child(
                        rune_kit::IconButton::new(&icons::CLOSE)
                            .label(format!("Remove exclusion {} on {}", e.pattern, e.scope))
                            .disabled(applying)
                            .on_press(move |s: &mut AppState| {
                                if s.routing.apply != ApplyStatus::Applying && i < s.routing.exclusions.len() {
                                    s.routing.exclusions.remove(i);
                                    s.routing.dirty = true;
                                }
                            })
                            .build(&t.k)
                            .key(format!("routing-excl-{i}-remove")),
                    ),
            );
        }
    }
    c.child(
        row()
            .key("routing-excl-form")
            .w_full()
            .gap(8.0)
            .center_y()
            .flex_wrap()
            .child(grow_input(
                TextInput::new(&r.new_excl_scope)
                    .label("Scope")
                    .placeholder("provider or credential")
                    .width(None)
                    .disabled(applying)
                    .on_edit(|s: &mut AppState| &mut s.routing.new_excl_scope)
                    .on_submit(|s: &mut AppState, _: &mut Tx| add_exclusion(s))
                    .build(&t.k)
                    .key("routing-excl-scope"),
                120.0,
            ))
            .child(grow_input(
                TextInput::new(&r.new_excl_pattern)
                    .label("Model pattern")
                    .placeholder("gpt-*-mini")
                    .width(None)
                    .disabled(applying)
                    .on_edit(|s: &mut AppState| &mut s.routing.new_excl_pattern)
                    .on_submit(|s: &mut AppState, _: &mut Tx| add_exclusion(s))
                    .build(&t.k)
                    .key("routing-excl-pattern"),
                110.0,
            ))
            .child(
                Button::new("Add rule")
                    .icon(&icons::PLUS)
                    .variant(ButtonVariant::Outline)
                    .disabled(applying || r.new_excl_scope.text.trim().is_empty() || r.new_excl_pattern.text.trim().is_empty())
                    .on_press(add_exclusion)
                    .build(&t.k)
                    .key("routing-excl-add"),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::routing::build_routing_board;
    use serde_json::json;

    fn board() -> RoutingBoard {
        let raw = json!({
            "routing": {"strategy": "weighted-round-robin"},
            "api-keys": {
                "codex": [{"name": "main", "keys": [{"api-key": "sk-abcdef123456", "weight": 3},
                                                      {"api-key": "sk-zz", "excluded-models": ["gpt-x"]}]}],
                "openai-compatibility": [{"name": "router", "keys": [{"api-key": "k1"}, {"api-key": "k2", "weight": 0}]}]
            }
        });
        build_routing_board(&raw, &[])
    }

    /// Tests share the single baseline slot; run the ones that load a board one at a time.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn loaded() -> AppState {
        let mut s = AppState::default();
        install_board(&mut s, 7, board());
        s.session.revision = 7;
        s
    }

    #[test]
    fn board_maps_to_pools_and_exclusions() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let s = loaded();
        let r = &s.routing;
        assert_eq!(r.strategy, Strategy::WeightedRoundRobin);
        assert_eq!(r.pools.len(), 2);
        assert_eq!(r.pools[0].provider, "codex");
        assert_eq!(r.pools[0].members.iter().map(|m| m.weight).collect::<Vec<_>>(), vec![3, 1]);
        assert_eq!(r.pools[1].members.len(), 2, "compat keys are one slot each");
        assert_eq!(r.pools[1].members[1].weight, 0);
        assert_eq!(r.exclusions, vec![Exclusion { scope: "codex · main".into(), pattern: "gpt-x".into() }]);
        assert!(!r.dirty);
    }

    #[test]
    fn draft_sends_only_changed_weights_and_reports_the_rest() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = loaded();
        let base = baseline_for(7).unwrap();
        assert!(build_draft(&s.routing, &base).plan.is_empty());

        step_weight(&mut s, 1, 0, 4);
        s.routing.strategy = Strategy::FillFirst;
        s.routing.pools[0].members[1].enabled = false;
        s.routing.aliases.push(ModelAlias { from: "a".into(), to: "b".into(), provider: String::new() });
        let draft = build_draft(&s.routing, &base);
        assert_eq!(draft.plan.settings.strategy, Some(RoutingStrategy::FillFirst));
        // The untouched slot keeps its stored value (0), the edited slot carries the new weight.
        assert_eq!(draft.plan.weights.get("compat:0"), Some(&vec![Some(5), Some(0)]));
        assert_eq!(draft.plan.weights.len(), 1);
        assert_eq!(draft.not_writable.len(), 2, "{:?}", draft.not_writable);
    }

    #[test]
    fn finish_apply_reports_three_buckets_and_rebases_applied_writes() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = loaded();
        step_weight(&mut s, 0, 0, 1);
        s.routing.strategy = Strategy::RoundRobin;
        let base = baseline_for(7).unwrap();
        let draft = build_draft(&s.routing, &base);
        let result = RoutingApplyResult {
            applied: vec![],
            failed: Some(crate::api::types::RoutingFailure {
                key: "config".into(),
                error: crate::api::ApiError::Network("down".into()),
            }),
            unattempted: vec!["key:codex:0:0".into(), "settings".into()],
        };
        finish_apply(&mut s, 7, &draft.plan, result, vec!["x".into()]);
        let ApplyStatus::Done(report) = &s.routing.apply else { panic!("report") };
        assert!(report.applied.is_empty());
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.unattempted.len(), 3);
        assert!(s.routing.dirty, "failed edits stay pending");
    }

    #[test]
    fn keyless_compat_members_get_a_locked_placeholder() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let raw = json!({
            "routing": {"strategy": "round-robin"},
            "api-keys": {"openai-compatibility": [{"name": "empty", "base-url": "https://x.example/v1"}]}
        });
        let board = build_routing_board(&raw, &[]);
        let pools = pools_from_board(&board);
        let pool = pools.iter().find(|p| p.provider == "openai-compatibility").expect("compat pool");
        assert_eq!(pool.members.len(), 1, "placeholder instead of an empty pool");
        let m = &pool.members[0];
        assert!(is_keyless(m));
        assert_eq!(m.weight, 0);
        assert_eq!(shares(pool, Strategy::RoundRobin), vec![0.0], "a keyless member never serves");

        let mut s = AppState::default();
        install_board(&mut s, 9, board);
        s.session.revision = 9;
        assert!(locked_ids(9).contains(&m.credential_id));
        step_weight(&mut s, 0, 0, 3);
        assert_eq!(s.routing.pools[0].members[0].weight, 0, "placeholder weight is locked");
        assert!(!s.routing.dirty);
    }

    #[test]
    fn edits_are_ignored_while_applying_and_local_only_edits_reset() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = loaded();
        s.routing.apply = ApplyStatus::Applying;
        step_weight(&mut s, 0, 0, 1);
        s.routing.new_alias_from = rune::TextEdit::new("a");
        s.routing.new_alias_to = rune::TextEdit::new("b");
        add_alias(&mut s);
        assert!(!s.routing.dirty && s.routing.aliases.is_empty());

        s.routing.apply = ApplyStatus::Idle;
        add_alias(&mut s);
        assert!(s.routing.dirty);
        assert!(pending_draft(&s).is_some_and(|d| d.plan.is_empty() && !d.not_writable.is_empty()));
        reset_local_edits(&mut s);
        assert!(!s.routing.dirty && s.routing.aliases.is_empty());
    }

    #[test]
    fn shares_follow_strategy() {
        let pool = Pool {
            name: "p".into(),
            provider: "p".into(),
            members: vec![
                PoolMember { credential_id: "a".into(), label: "a".into(), weight: 3, enabled: true },
                PoolMember { credential_id: "b".into(), label: "b".into(), weight: 1, enabled: true },
                PoolMember { credential_id: "c".into(), label: "c".into(), weight: 5, enabled: false },
            ],
        };
        assert_eq!(shares(&pool, Strategy::WeightedRoundRobin), vec![0.75, 0.25, 0.0]);
        assert_eq!(shares(&pool, Strategy::RoundRobin), vec![0.5, 0.5, 0.0]);
        assert_eq!(shares(&pool, Strategy::FillFirst), vec![1.0, 0.0, 0.0]);
    }
}
