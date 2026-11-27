//! Turning edits into actions: planning against a scratch copy of the graph, repairs, the
//! structure check, and the plain words for each action.

use crate::{Edit, pin_list, repair};
use anyhow::{Result, anyhow, bail};
use std::collections::BTreeMap;
use tir_core::{
    Action, Graph, Node, NodeId, NodeSchema, ParamKind, ParamValue, PinRef, Registry, Wire,
};

/// A planned change: the actions to apply plus the words for the log.
#[derive(Debug, Default)]
pub struct Plan {
    pub actions: Vec<Action>,
    /// Notes for the log; repairs start with [`repair::NOTE`].
    pub warnings: Vec<String>,
    /// The model's raw replies that led to this plan, in order (for the bench's records).
    pub replies: Vec<String>,
}

impl Plan {
    /// The repairs made to this plan, without their prefix.
    pub fn repairs(&self) -> impl Iterator<Item = &str> {
        self.warnings
            .iter()
            .filter_map(|w| w.strip_prefix(repair::NOTE))
    }
}

/// Planning failed after the correction round. Carries the model's raw replies so a
/// benchmark can keep them and plan them again offline.
#[derive(Debug)]
pub struct PlanFailed {
    pub message: String,
    pub replies: Vec<String>,
}

impl std::fmt::Display for PlanFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for PlanFailed {}

pub(crate) fn json_to_param(kind: &ParamKind, v: &serde_json::Value) -> Option<ParamValue> {
    match kind {
        ParamKind::Float { .. } => v.as_f64().map(|x| ParamValue::Float(x as f32)),
        ParamKind::Int { .. } | ParamKind::Seed { .. } => v
            .as_i64()
            .or_else(|| v.as_f64().map(|x| x.round() as i64))
            .map(|x| ParamValue::Int(x as i32)),
        ParamKind::Bool { .. } => v.as_bool().map(ParamValue::Bool),
        ParamKind::Enum { options, .. } => v.as_str().and_then(|s| {
            options
                .iter()
                .find(|o| o.eq_ignore_ascii_case(s))
                .map(|o| ParamValue::Enum(o.clone()))
        }),
        ParamKind::Text { .. } => v.as_str().map(|s| ParamValue::Text(s.to_string())),
        // Painting, drawing paths, placing shapes, sculpting and picking files are done by
        // hand.
        ParamKind::Strokes
        | ParamKind::Paths
        | ParamKind::Shapes
        | ParamKind::Sculpt
        | ParamKind::File { .. } => None,
    }
}

/// Checks that a valid plan still makes sense for this terrain, so the correction round can
/// catch the common misses (a sea or lake level outside the height range floods nothing or
/// everything).
pub(crate) fn sanity(plan: &Plan, height_range: Option<(f32, f32)>) -> Result<()> {
    let Some((lo, hi)) = height_range else {
        return Ok(());
    };
    for a in &plan.actions {
        let (type_id, level) = match a {
            Action::AddNode { node } if node.type_id == "sea" => (
                node.type_id.clone(),
                node.params.get("level").and_then(|v| match v {
                    ParamValue::Float(x) => Some(*x),
                    _ => None,
                }),
            ),
            Action::SetParam { name, new, .. } if name == "level" => (
                "sea".to_string(),
                match new {
                    ParamValue::Float(x) => Some(*x),
                    _ => None,
                },
            ),
            _ => continue,
        };
        if let Some(level) = level
            && (level <= lo || level >= hi)
        {
            bail!(
                "{type_id} level {level:.0} m is outside the terrain's range ({lo:.0} m to {hi:.0} m): it would flood nothing or everything. Pick a level inside the range."
            );
        }
    }
    Ok(())
}

/// The schema of a node in `g`; a missing node or a type the registry lacks is an error, never a panic.
fn schema_of<'r>(registry: &'r Registry, g: &Graph, id: NodeId) -> Result<&'r NodeSchema> {
    let n = g
        .nodes
        .get(&id)
        .ok_or_else(|| anyhow!("node {} is not in the graph", id.0))?;
    registry
        .schema(&n.type_id)
        .ok_or_else(|| anyhow!("node {} has unknown type `{}`", id.0, n.type_id))
}

/// `actions` applied in order to a copy of `graph`, each one [`Action::validated`] against
/// `registry` first: the checked actions (numbers brought into range) and the graph they
/// leave. An action that does not fit the node schemas, or does not apply, is an error that
/// feeds the correction round. Every plan the assistant returns, and every graph it builds
/// from one to check or render, goes through here.
pub(crate) fn apply_checked(
    graph: &Graph,
    registry: &Registry,
    actions: &[Action],
) -> Result<(Vec<Action>, Graph)> {
    let mut g = graph.clone();
    let mut checked = Vec::with_capacity(actions.len());
    for a in actions {
        let a = a
            .validated(&g, registry)
            .map_err(|e| anyhow!("the plan does not fit the node library: {e}"))?;
        a.apply(&mut g)
            .map_err(|e| anyhow!("the plan did not apply: {e}"))?;
        checked.push(a);
    }
    Ok((checked, g))
}

/// Leave out a wire the plan connects and later disconnects again (repair taking out a wire
/// of the wrong kind, or the model wiring the same input twice), so no step of the plan ever
/// holds it. Only when everything in between is an edit that cannot depend on that wire
/// (adding a node, a setting, another wire, the output, bypass); otherwise the pair stays and
/// [`apply_checked`] judges it.
fn drop_undone_wires(actions: &mut Vec<Action>) {
    let independent = |a: &Action, w: &Wire| match a {
        Action::Connect { wire } | Action::Disconnect { wire } => wire != w,
        Action::AddNode { .. }
        | Action::SetParam { .. }
        | Action::SetOutput { .. }
        | Action::SetBypass { .. } => true,
        _ => false,
    };
    let mut i = 0;
    while i < actions.len() {
        if let Action::Disconnect { wire: w } = actions[i]
            && let Some(c) = actions[..i]
                .iter()
                .rposition(|a| matches!(a, Action::Connect { wire } if *wire == w))
            && actions[c + 1..i].iter().all(|a| independent(a, &w))
        {
            actions.remove(i);
            actions.remove(c);
            i -= 1;
            continue;
        }
        i += 1;
    }
}

/// Turn edits into actions against `graph`. Aliases from `add` edits resolve within the plan;
/// the graph itself is not modified (a scratch copy tracks ids and wires).
///
/// The plan is then repaired (see [`repair`]): sources a later wire pushed out of a two-input
/// Blend are put back (in its free pin, or through a chained Blend), wires of the wrong kind
/// are dropped, a colour or sea result moves to the height feeding it, and nodes the plan
/// added that feed nothing are removed. Each repair is a note starting with [`repair::NOTE`].
/// What repair cannot fix is an error naming the node, the pin and the kind it needs.
pub fn plan(edits: &[Edit], graph: &Graph, registry: &Registry) -> Result<Plan> {
    let mut g = graph.clone();
    let mut aliases: BTreeMap<String, NodeId> = BTreeMap::new();
    let mut out = Plan::default();
    let ref_notes = std::cell::RefCell::new(Vec::<String>::new());
    let not_digit = |c: char| !c.is_ascii_digit();
    let resolve = |s: &str, aliases: &BTreeMap<String, NodeId>, g: &Graph| -> Result<NodeId> {
        // Models write "e1", "e1.0" (with a pin), "node 5", "n5" or "#5": accept all of them.
        let key = s.trim();
        let key = match key.rsplit_once('.') {
            Some((a, b)) if !a.is_empty() && b.chars().all(|c| c.is_ascii_digit()) => a,
            _ => key,
        };
        // An alias counts only while its node is still in the scratch graph (a Remove drops it).
        if let Some(id) = aliases.get(key)
            && g.nodes.contains_key(id)
        {
            return Ok(*id);
        }
        let digits = key.trim_start_matches(not_digit);
        if let Ok(n) = digits.parse::<u64>() {
            if g.nodes.contains_key(&NodeId(n)) {
                return Ok(NodeId(n));
            }
            // A number that is no node, but one alias of this reply carries it ("13" for "n13").
            let same: Vec<(&String, &NodeId)> = aliases
                .iter()
                .filter(|(a, id)| {
                    a.trim_start_matches(not_digit) == digits && g.nodes.contains_key(id)
                })
                .collect();
            if let [(a, id)] = same.as_slice() {
                ref_notes.borrow_mut().push(format!(
                    "{}`{s}` is not a node; read it as `{a}` from this reply",
                    repair::NOTE
                ));
                return Ok(**id);
            }
        }
        let ci: Vec<(&String, &NodeId)> = aliases
            .iter()
            .filter(|(a, id)| a.eq_ignore_ascii_case(key) && g.nodes.contains_key(id))
            .collect();
        if let [(a, id)] = ci.as_slice() {
            ref_notes.borrow_mut().push(format!(
                "{}`{s}` read as `{a}` from this reply",
                repair::NOTE
            ));
            return Ok(**id);
        }
        Err(anyhow!(
            "`{s}` is not a node: the existing node ids are [{}] and the aliases added so far in this reply are [{}]; add a node before wiring or setting it",
            g.nodes
                .keys()
                .filter(|id| graph.nodes.contains_key(id))
                .map(|id| id.0.to_string())
                .collect::<Vec<_>>()
                .join(", "),
            aliases
                .iter()
                .filter(|(_, id)| g.nodes.contains_key(id))
                .map(|(a, _)| a.clone())
                .collect::<Vec<_>>()
                .join(", ")
        ))
    };
    let mut displaced: Vec<repair::Displaced> = Vec::new();
    let mut cursor = g
        .nodes
        .values()
        .map(|n| n.pos[0])
        .fold(f32::NEG_INFINITY, f32::max);
    if !cursor.is_finite() {
        cursor = 40.0;
    }
    for e in edits {
        match e {
            Edit::Add {
                id,
                type_id,
                params,
            } => {
                let schema = registry
                    .schema(type_id)
                    .ok_or_else(|| anyhow!("no node type `{type_id}`"))?;
                let mut p = schema.default_params();
                for (k, v) in params {
                    match schema.param_schema(k) {
                        Some(ps) => match json_to_param(&ps.kind, v) {
                            Some(val) => {
                                p.insert(k.clone(), ps.clamp(val));
                            }
                            None => out
                                .warnings
                                .push(format!("{type_id}.{k}: ignored value {v}")),
                        },
                        None => out
                            .warnings
                            .push(format!("{type_id} has no parameter `{k}`")),
                    }
                }
                cursor += 240.0;
                let nid = g.alloc_id();
                let node = Node {
                    id: nid,
                    type_id: type_id.clone(),
                    params: p,
                    pos: [cursor, 120.0],
                    bypass: false,
                    note: String::new(),
                    locked: false,
                    frozen: false,
                };
                g.nodes.insert(nid, node.clone());
                aliases.insert(id.clone(), nid);
                out.actions.push(Action::AddNode { node });
            }
            Edit::Set { node, param, value } => {
                let nid = resolve(node, &aliases, &g)?;
                let schema = schema_of(registry, &g, nid)?;
                let n = &g.nodes[&nid];
                let Some(ps) = schema.param_schema(param) else {
                    out.warnings
                        .push(format!("{} has no parameter `{param}`; skipped", n.type_id));
                    continue;
                };
                let Some(val) = json_to_param(&ps.kind, value) else {
                    out.warnings
                        .push(format!("{}.{param}: bad value {value}; skipped", n.type_id));
                    continue;
                };
                let val = ps.clamp(val);
                let old = n.params.get(param).cloned();
                if let Some(n) = g.nodes.get_mut(&nid) {
                    n.params.insert(param.clone(), val.clone());
                }
                out.actions.push(Action::SetParam {
                    node: nid,
                    name: param.clone(),
                    old,
                    new: val,
                });
            }
            Edit::Wire {
                from,
                out: o,
                to,
                input,
            } => {
                let a = resolve(from, &aliases, &g)?;
                let b = resolve(to, &aliases, &g)?;
                let sa = schema_of(registry, &g, a)?;
                let sb = schema_of(registry, &g, b)?;
                if sa.outputs.get(*o as usize).is_none() {
                    bail!(
                        "node {} ({}) has no output {o}; its outputs are {}",
                        a.0,
                        sa.type_id,
                        pin_list(&sa.outputs)
                    );
                }
                let is_blend = sb.type_id == "blend";
                if sb.inputs.get(*input as usize).is_none() {
                    if is_blend {
                        // A third height aimed at a two-input Blend: chained in after planning.
                        displaced.push(repair::Displaced {
                            blend: b,
                            source: PinRef { node: a, pin: *o },
                        });
                        continue;
                    }
                    bail!(
                        "node {} ({}) has no input {input}; its inputs are {}",
                        b.0,
                        sb.type_id,
                        pin_list(&sb.inputs)
                    );
                }
                let wire = Wire {
                    from: PinRef { node: a, pin: *o },
                    to: PinRef {
                        node: b,
                        pin: *input,
                    },
                };
                if let Some(old) = g.wires.iter().find(|w| w.to == wire.to).cloned() {
                    if is_blend && *input < 2 && old.from != wire.from {
                        displaced.push(repair::Displaced {
                            blend: b,
                            source: old.from,
                        });
                    }
                    g.wires.retain(|w| w.to != wire.to);
                    out.actions.push(Action::Disconnect { wire: old });
                }
                g.wires.insert(wire);
                out.actions.push(Action::Connect { wire });
            }
            Edit::Unwire { to, input } => {
                let b = resolve(to, &aliases, &g)?;
                let pin = PinRef {
                    node: b,
                    pin: *input,
                };
                if let Some(old) = g.wires.iter().find(|w| w.to == pin).cloned() {
                    if schema_of(registry, &g, b)?.type_id == "blend" && *input < 2 {
                        displaced.push(repair::Displaced {
                            blend: b,
                            source: old.from,
                        });
                    }
                    g.wires.retain(|w| w.to != pin);
                    out.actions.push(Action::Disconnect { wire: old });
                }
            }
            Edit::Remove { node } => {
                let nid = resolve(node, &aliases, &g)?;
                let a = Action::remove_node(&g, nid)
                    .ok_or_else(|| anyhow!("node {} cannot be removed", nid.0))?;
                a.apply(&mut g)?;
                aliases.retain(|_, id| *id != nid);
                out.actions.push(a);
            }
            Edit::Group {
                name,
                nodes,
                entry,
                exit,
            } => {
                let members = nodes
                    .iter()
                    .map(|n| resolve(n, &aliases, &g))
                    .collect::<Result<Vec<_>>>()?;
                let pin = |s: &Option<String>| -> Result<Option<PinRef>> {
                    let Some(s) = s else { return Ok(None) };
                    let node = resolve(s, &aliases, &g)?;
                    let pin = match s.trim().rsplit_once('.') {
                        Some((_, p)) => p.parse().unwrap_or(0),
                        None => 0,
                    };
                    Ok(Some(PinRef { node, pin }))
                };
                let (entry, exit) = (pin(entry)?, pin(exit)?);
                // Only land enters a group: a Direction or mask input is never its entry.
                let entry = match entry {
                    Some(p) if !tir_core::groups::takes_land(&g, registry, p) => {
                        out.warnings.push(format!(
                            "group {name:?}: input {}.{} is not a Height input, so it cannot be \
                             where the land enters; the group has no entry",
                            p.node.0, p.pin
                        ));
                        None
                    }
                    e => e,
                };
                let mut group = tir_core::Group::new(g.next_group_id(), name, members);
                group.entry = entry;
                group.exit = exit;
                let a = Action::CreateGroup { group };
                a.apply(&mut g)?;
                out.actions.push(a);
            }
            Edit::Ungroup { group } => {
                let id = match group {
                    serde_json::Value::Number(n) => n.as_u64(),
                    serde_json::Value::String(s) => s
                        .trim_start_matches(|c: char| !c.is_ascii_digit())
                        .parse()
                        .ok(),
                    _ => None,
                }
                .ok_or_else(|| anyhow!("unknown group `{group}`"))?;
                let a = tir_core::groups::ungroup(&g, tir_core::GroupId(id))
                    .map_err(|e| anyhow!("group {id}: {e}"))?;
                a.apply(&mut g)?;
                out.actions.push(a);
            }
            Edit::Bypass { node, on } => {
                let nid = resolve(node, &aliases, &g)?;
                let old = g.nodes[&nid].bypass;
                if old != *on {
                    if let Some(n) = g.nodes.get_mut(&nid) {
                        n.bypass = *on;
                    }
                    out.actions.push(Action::SetBypass {
                        node: nid,
                        old,
                        new: *on,
                    });
                }
            }
            Edit::Output { node } => {
                let nid = resolve(node, &aliases, &g)?;
                let old = g.output;
                g.output = Some(nid);
                out.actions.push(Action::SetOutput {
                    old,
                    new: Some(nid),
                });
            }
        }
    }
    out.warnings.append(&mut ref_notes.borrow_mut());
    // Repairs, on top of what the edits did.
    let added: std::collections::BTreeSet<NodeId> = g
        .nodes
        .keys()
        .filter(|id| !graph.nodes.contains_key(id))
        .copied()
        .collect();
    let mut rep = repair::Repairs::default();
    repair::chain_displaced(&mut g, &displaced, &added, &mut rep, &mut cursor)?;
    let mut more = repair::repair_graph(graph, &mut g, registry)?;
    rep.actions.append(&mut more.actions);
    rep.notes.append(&mut more.notes);
    out.actions.append(&mut rep.actions);
    out.warnings
        .extend(rep.notes.iter().map(|n| format!("{}{n}", repair::NOTE)));
    drop_unused_normalizes(graph, &mut g, registry, &mut out)?;
    explicit_height_masks(graph, &mut g, registry, &mut out)?;
    check_structure(&g, registry, &more.dropped)?;
    // Whatever the edits and repairs above let through, the plan never carries a setting a
    // node lacks, a value of the wrong kind or out of range, or a wire between pins that do
    // not exist or do not fit: every action is checked against the node schemas in turn.
    drop_undone_wires(&mut out.actions);
    out.actions = apply_checked(graph, registry, &out.actions)?.0;
    // Graph lints the edits introduce (ones already there are not the plan's doing).
    let before = tir_core::lint::lint(graph, registry);
    out.warnings.extend(
        tir_core::lint::lint(&g, registry)
            .into_iter()
            .filter(|w| !before.contains(w)),
    );
    Ok(out)
}

/// A Normalize that fed something in `before` and feeds nothing once the plan's edits are
/// done (the plan unwired the mask input it was put in for, or removed that node) goes too,
/// as the nodes a plan adds that feed nothing do: one note each.
fn drop_unused_normalizes(
    before: &Graph,
    g: &mut Graph,
    registry: &Registry,
    out: &mut Plan,
) -> Result<()> {
    use tir_core::height_mask::{NORMALIZE, node_name};
    let unused: Vec<NodeId> = g
        .nodes
        .values()
        .filter(|n| {
            n.type_id == NORMALIZE
                && g.output != Some(n.id)
                && g.outputs_of(n.id).next().is_none()
                && before.nodes.contains_key(&n.id)
                && before.outputs_of(n.id).next().is_some()
        })
        .map(|n| n.id)
        .collect();
    for id in unused {
        let source = g
            .input_wire(PinRef { node: id, pin: 0 })
            .map(|w| node_name(g, registry, w.from.node));
        let Some(a) = Action::remove_node(g, id) else {
            continue;
        };
        a.apply(g)?;
        out.actions.push(a);
        out.warnings.push(match source {
            Some(s) => {
                format!("Removed the Normalize that made {s} into a mask: nothing uses it now.")
            }
            None => "Removed a Normalize that nothing uses now.".into(),
        });
    }
    Ok(())
}

/// A Height the plan wires into a Mask input goes through a Normalize, as it does when wired
/// on the canvas (`tir_core::height_mask`): one note each. Wires already in `before` are left
/// as they are.
fn explicit_height_masks(
    before: &Graph,
    g: &mut Graph,
    registry: &Registry,
    out: &mut Plan,
) -> Result<()> {
    use tir_core::height_mask;
    let wires: Vec<Wire> = g
        .wires
        .iter()
        .filter(|w| {
            !before.wires.contains(w) && height_mask::needs_normalize(g, registry, w.from, w.to)
        })
        .copied()
        .collect();
    for wire in wires {
        let undo = Action::Disconnect { wire };
        undo.apply(g)?;
        let (steps, _) = height_mask::connect_steps(g, registry, wire.from, wire.to)
            .map_err(|e| anyhow!("{e}"))?;
        for a in &steps {
            a.apply(g)?;
        }
        out.actions.push(undo);
        out.actions.extend(steps);
        out.warnings.push(height_mask::inserted_note(
            &height_mask::node_name(g, registry, wire.from.node),
            &height_mask::node_name(g, registry, wire.to.node),
        ));
    }
    Ok(())
}

/// The graph the plan leaves behind must cook: every required input wired, every wire
/// carrying a kind the input accepts (height into mask is fine, through its Normalize; mask or colour into height is
/// not). Errors here feed the correction round: every problem at once, each naming the node,
/// the pin and the kind it needs. `dropped` are wires repair took out, so an input they leave
/// empty can say why.
fn check_structure(g: &Graph, registry: &Registry, dropped: &[repair::Dropped]) -> Result<()> {
    let mut problems = Vec::new();
    for (id, n) in &g.nodes {
        let Some(schema) = registry.schema(&n.type_id) else {
            continue;
        };
        for (i, pin) in schema.inputs.iter().enumerate() {
            let wire = g.inputs_of(*id).find(|w| w.to.pin as usize == i);
            match wire {
                None if !pin.optional => {
                    let why = dropped
                        .iter()
                        .find(|d| d.wire.to.node == *id && d.wire.to.pin as usize == i)
                        .map(|d| {
                            format!(
                                " (the wire from node {} output {} was dropped: it carried {} and this input takes {})",
                                d.wire.from.node.0,
                                d.wire.from.pin,
                                d.carried.map(|k| k.label()).unwrap_or("nothing"),
                                pin.kind.label()
                            )
                        })
                        .unwrap_or_default();
                    problems.push(format!(
                        "node {} ({}) has nothing wired into its required input {i} `{}`, which takes {}{why}; wire a {} output into {}.{}",
                        id.0,
                        n.type_id,
                        pin.name,
                        pin.kind.label(),
                        pin.kind.label(),
                        id.0,
                        pin.name
                    ));
                }
                None => {}
                Some(w) => {
                    let from_kind = g
                        .nodes
                        .get(&w.from.node)
                        .and_then(|f| registry.schema(&f.type_id))
                        .and_then(|s| s.outputs.get(w.from.pin as usize))
                        .map(|o| o.kind);
                    if !from_kind.is_some_and(|k| pin.accepts(k)) {
                        problems.push(format!(
                            "wire {}.{} -> {}.{} carries {} but input `{}` of node {} ({}) takes {}",
                            w.from.node.0,
                            w.from.pin,
                            id.0,
                            i,
                            from_kind.map(|k| k.label()).unwrap_or("nothing"),
                            pin.name,
                            id.0,
                            n.type_id,
                            if pin.mask_only {
                                "Mask only"
                            } else {
                                pin.kind.label()
                            }
                        ));
                    }
                }
            }
        }
    }
    if !problems.is_empty() {
        bail!("{}", problems.join("; "));
    }
    Ok(())
}

/// Plain words for one action, for the plan list and the log.
pub fn describe(a: &Action) -> String {
    match a {
        Action::AddNode { node } => {
            let params: Vec<String> = node
                .params
                .iter()
                .map(|(k, v)| format!("{k}={}", v.describe()))
                .collect();
            format!(
                "add {} (node {}) {}",
                node.type_id,
                node.id.0,
                params.join(" ")
            )
        }
        Action::RemoveNode { node, .. } => format!("remove {} (node {})", node.type_id, node.id.0),
        Action::RestoreNode { node, .. } => {
            format!("restore {} (node {})", node.type_id, node.id.0)
        }
        Action::UnsetParam { node, name, .. } => format!("reset node {}.{name}", node.0),
        Action::Connect { wire } => format!(
            "wire {}.{} → {}.{}",
            wire.from.node.0, wire.from.pin, wire.to.node.0, wire.to.pin
        ),
        Action::Disconnect { wire } => format!(
            "unwire {}.{} → {}.{}",
            wire.from.node.0, wire.from.pin, wire.to.node.0, wire.to.pin
        ),
        Action::SetParam {
            node, name, new, ..
        } => {
            format!("set node {}.{name} = {}", node.0, new.describe())
        }
        Action::MoveNode { node, .. } => format!("move node {}", node.0),
        Action::SetBypass { node, new, .. } => {
            format!("{} node {}", if *new { "bypass" } else { "enable" }, node.0)
        }
        Action::SetNote { node, .. } => format!("note on node {}", node.0),
        Action::SetLocked { node, new, .. } => {
            format!("{} node {}", if *new { "lock" } else { "unlock" }, node.0)
        }
        Action::SetFrozen { node, new, .. } => {
            format!(
                "{} node {}",
                if *new { "freeze" } else { "unfreeze" },
                node.0
            )
        }
        Action::SetOutput { new, .. } => match new {
            Some(n) => format!("output = node {}", n.0),
            None => "output = none".into(),
        },
        Action::Group { label, actions } => format!(
            "{label}: {}",
            actions.iter().map(describe).collect::<Vec<_>>().join("; ")
        ),
        Action::SetPromoted { new, .. } => {
            let sliders: Vec<String> = new
                .iter()
                .map(|p| format!("{} (node {}.{})", p.label, p.node.0, p.param))
                .collect();
            if sliders.is_empty() {
                "sliders: none".into()
            } else {
                format!("sliders: {}", sliders.join(", "))
            }
        }
        Action::CreateGroup { group } => {
            let nodes: Vec<String> = group.members.iter().map(|n| n.0.to_string()).collect();
            format!(
                "group {} \"{}\" (nodes {})",
                group.id.0,
                group.name,
                nodes.join(", ")
            )
        }
        Action::DeleteGroup { group } => format!("ungroup {} \"{}\"", group.id.0, group.name),
        Action::SetGroup { new, .. } => format!(
            "{} {} \"{}\"",
            a.describe().to_lowercase(),
            new.id.0,
            new.name
        ),
        Action::SetMaterials { new, .. } => match new {
            Some(m) => format!(
                "material: {}",
                m.layers
                    .iter()
                    .map(|l| l.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            None => "material: none".into(),
        },
        Action::AddStroke { node, .. } | Action::RemoveStroke { node, .. } => {
            format!("{} on node {}", a.describe().to_lowercase(), node.0)
        }
    }
}
