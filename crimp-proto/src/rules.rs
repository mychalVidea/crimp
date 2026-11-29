use crate::config::{Config, DenyRule, NodeMatcher, RouteRule};
use crate::graph::{AudioGraph, LinkInfo, NodeInfo, PortDirection, PortInfo, ResolvedLink};
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DenyAction {
    DestroyLink { link_id: u32, rule_name: String },
    Allow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteAction {
    DestroyCompetingLink {
        link_id: u32,
        rule_name: String,
    },
    CreateLink {
        output_node_id: u32,
        output_port_id: u32,
        input_node_id: u32,
        input_port_id: u32,
        rule_name: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DspTarget {
    pub quantum: Option<u32>,
    pub rate: Option<u32>,
    pub active_profile: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RuleEngine {
    config: Config,
}

impl RuleEngine {
    #[must_use]
    pub fn new(config: Config) -> Self {
        Self { config }
    }

    #[must_use]
    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn update_config(&mut self, config: Config) {
        self.config = config;
    }

    #[must_use]
    pub fn evaluate_link(&self, link: &ResolvedLink<'_>) -> DenyAction {
        if let Some(rule) = self.find_matching_deny(
            link.output_node,
            link.output_port,
            link.input_node,
            link.input_port,
        ) {
            return DenyAction::DestroyLink {
                link_id: link.link.id,
                rule_name: rule.name.clone(),
            };
        }
        DenyAction::Allow
    }

    /// Zjistí, zda daný ručně vytvářený nebo existující link spadá pod nějaké `[[deny]]` pravidlo.
    #[must_use]
    pub fn find_deny_for_endpoints(
        &self,
        output_node: Option<&NodeInfo>,
        output_port: Option<&PortInfo>,
        input_node: Option<&NodeInfo>,
        input_port: Option<&PortInfo>,
    ) -> Option<&DenyRule> {
        self.find_matching_deny(output_node, output_port, input_node, input_port)
    }

    /// Vrátí zapnuté exkluzivní `[[route]]` pravidlo ze stejného zdroje, které míří jinam než na cíl
    /// a po vytvoření by tak ihned zničilo neperzistentní ruční spojení.
    #[must_use]
    pub fn find_conflicting_exclusive_route(
        &self,
        output_node: Option<&NodeInfo>,
        output_port: Option<&PortInfo>,
        input_node: Option<&NodeInfo>,
        input_port: Option<&PortInfo>,
    ) -> Option<&RouteRule> {
        self.config
            .route
            .iter()
            .filter(|rule| rule.enabled && rule.exclusive)
            .find(|rule| {
                matcher_matches_endpoint(&rule.source, output_node, output_port)
                    && !matcher_matches_endpoint(&rule.target, input_node, input_port)
            })
    }

    /// Vrátí název zapnutého `[[route]]` pravidla, které odpovídá existujícímu linku.
    #[must_use]
    pub fn matching_route_for_link(&self, link: &ResolvedLink<'_>) -> Option<String> {
        self.config
            .route
            .iter()
            .filter(|rule| rule.enabled)
            .find(|rule| {
                matcher_matches_endpoint(&rule.source, link.output_node, link.output_port)
                    && matcher_matches_endpoint(&rule.target, link.input_node, link.input_port)
            })
            .map(|rule| rule.name.clone())
    }

    /// Vrátí uživatelský alias uzlu, pokud odpovídá některému pravidlu `[[alias]]`.
    #[must_use]
    pub fn resolve_alias(&self, node: &NodeInfo) -> Option<String> {
        self.config
            .alias
            .iter()
            .rfind(|a| matcher_matches_node(&a.matcher, node))
            .map(|a| a.display_name.clone())
    }

    fn find_matching_deny(
        &self,
        output_node: Option<&NodeInfo>,
        output_port: Option<&PortInfo>,
        input_node: Option<&NodeInfo>,
        input_port: Option<&PortInfo>,
    ) -> Option<&DenyRule> {
        self.config
            .deny
            .iter()
            .filter(|rule| rule.enabled)
            .find(|rule| {
                matcher_matches_endpoint(&rule.source, output_node, output_port)
                    && matcher_matches_endpoint(&rule.target, input_node, input_port)
            })
    }

    #[must_use]
    pub fn plan_routes(&self, graph: &AudioGraph) -> Vec<RouteAction> {
        self.plan_routes_with_in_flight(graph, &HashSet::new())
    }

    #[must_use]
    pub fn plan_routes_with_in_flight(
        &self,
        graph: &AudioGraph,
        in_flight_pairs: &HashSet<(u32, u32)>,
    ) -> Vec<RouteAction> {
        let mut actions = Vec::new();
        let mut planned_destroys = HashSet::new();
        let mut planned_creates = HashSet::new();

        for rule in self.config.route.iter().filter(|r| r.enabled) {
            self.plan_single_route(
                rule,
                graph,
                in_flight_pairs,
                &mut planned_destroys,
                &mut planned_creates,
                &mut actions,
            );
        }

        actions
    }

    fn plan_single_route(
        &self,
        rule: &RouteRule,
        graph: &AudioGraph,
        in_flight_pairs: &HashSet<(u32, u32)>,
        planned_destroys: &mut HashSet<u32>,
        planned_creates: &mut HashSet<(u32, u32)>,
        actions: &mut Vec<RouteAction>,
    ) {
        let candidate_targets: Vec<&NodeInfo> = graph
            .nodes()
            .filter(|node| matcher_matches_node(&rule.target, node))
            .collect();

        if candidate_targets.is_empty() {
            return;
        }

        let single_wire_only = rule.name.starts_with("Spojeno:")
            || (rule.source.port_name.is_some() && rule.target.port_name.is_some());

        if single_wire_only && has_matching_link_or_in_flight(rule, graph, in_flight_pairs) {
            return;
        }

        for source_node in graph.nodes() {
            if !matcher_matches_node(&rule.source, source_node) {
                continue;
            }

            let out_ports =
                filtered_ports(graph, source_node.id, PortDirection::Output, &rule.source);
            if out_ports.is_empty() {
                continue;
            }

            let out_port_ids: HashSet<u32> = out_ports.iter().map(|p| p.id).collect();
            let mut has_any_valid_target = false;

            for &target_node in &candidate_targets {
                if target_node.id == source_node.id {
                    continue;
                }

                let in_ports =
                    filtered_ports(graph, target_node.id, PortDirection::Input, &rule.target);
                if in_ports.is_empty() {
                    continue;
                }
                has_any_valid_target = true;

                for (out_port, in_port) in pair_ports(&out_ports, &in_ports) {
                    if graph
                        .find_link_between_ports(out_port.id, in_port.id)
                        .is_some()
                        || in_flight_pairs.contains(&(out_port.id, in_port.id))
                    {
                        continue;
                    }

                    if self
                        .find_matching_deny(
                            Some(source_node),
                            Some(out_port),
                            Some(target_node),
                            Some(in_port),
                        )
                        .is_some()
                    {
                        continue;
                    }

                    if planned_creates.insert((out_port.id, in_port.id)) {
                        actions.push(RouteAction::CreateLink {
                            output_node_id: source_node.id,
                            output_port_id: out_port.id,
                            input_node_id: target_node.id,
                            input_port_id: in_port.id,
                            rule_name: rule.name.clone(),
                        });
                    }
                }

                if single_wire_only {
                    break;
                }
            }

            if rule.exclusive && has_any_valid_target {
                for existing in graph.links_from_node(source_node.id) {
                    if !out_port_ids.contains(&existing.output_port_id) {
                        continue;
                    }
                    let protected_by_other_route =
                        graph.resolve_link(existing.id).is_some_and(|res| {
                            self.config.route.iter().any(|other| {
                                other.enabled
                                    && !std::ptr::eq(other, rule)
                                    && matcher_matches_endpoint(
                                        &other.source,
                                        res.output_node,
                                        res.output_port,
                                    )
                                    && matcher_matches_endpoint(
                                        &other.target,
                                        res.input_node,
                                        res.input_port,
                                    )
                            })
                        });
                    if !is_link_on_rule_target(existing, graph, &rule.target)
                        && !protected_by_other_route
                        && planned_destroys.insert(existing.id)
                    {
                        actions.push(RouteAction::DestroyCompetingLink {
                            link_id: existing.id,
                            rule_name: rule.name.clone(),
                        });
                    }
                }
            }

            if single_wire_only && has_any_valid_target {
                break;
            }
        }
    }

    #[must_use]
    pub fn evaluate_dsp(
        &self,
        graph: &AudioGraph,
        override_quantum: Option<u32>,
        override_rate: Option<u32>,
    ) -> DspTarget {
        let best_profile = self
            .config
            .dsp_profile
            .iter()
            .enumerate()
            .filter(|(_, profile)| profile.enabled)
            .filter(|(_, profile)| {
                graph
                    .nodes()
                    .any(|node| matcher_matches_node(&profile.source, node))
            })
            .max_by(|(idx_a, a), (idx_b, b)| {
                a.priority.cmp(&b.priority).then_with(|| idx_b.cmp(idx_a))
            })
            .map(|(_, profile)| profile);

        let mut target = DspTarget {
            quantum: best_profile
                .and_then(|p| p.quantum)
                .or(self.config.dsp.default_quantum),
            rate: best_profile
                .and_then(|p| p.rate)
                .or(self.config.dsp.default_rate),
            active_profile: best_profile.map(|p| p.name.clone()),
        };

        if let Some(q) = override_quantum {
            target.quantum = Some(q);
            target.active_profile = Some("manual-override".to_string());
        }
        if let Some(r) = override_rate {
            target.rate = Some(r);
            if target.active_profile.is_none() || override_quantum.is_none() {
                target.active_profile = Some("manual-override".to_string());
            }
        }

        target
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisconnectPersistResult {
    SavedDenyRule,
    RemovedRouteOnly,
    NoChange,
}

/// Vytvoří přesný matcher koncového portu (`node_name` + `application_name` + `media_class` + `port_name`),
/// který přežije restart aplikací i změnu číselných PipeWire ID.
#[must_use]
pub fn endpoint_matcher(node: &NodeInfo, port: &PortInfo) -> Option<NodeMatcher> {
    let matcher = NodeMatcher {
        node_name: node.node_name.clone().filter(|s| !s.trim().is_empty()),
        application_name: node
            .application_name
            .clone()
            .filter(|s| !s.trim().is_empty()),
        media_class: node.media_class.clone().filter(|s| !s.trim().is_empty()),
        port_name: port.port_name.clone().filter(|s| !s.trim().is_empty()),
    };
    (!matcher.is_empty()).then_some(matcher)
}

/// Ověří, zda v grafu existuje jiný živý link se stejnými matchery koncových portů
/// (např. při více identických streamech OBS). Zabraňuje předčasnému zablokování sourozence.
#[must_use]
pub fn has_other_matching_link(
    graph: &AudioGraph,
    excluded_link_id: u32,
    src_matcher: &NodeMatcher,
    dst_matcher: &NodeMatcher,
) -> bool {
    graph.links().any(|l| {
        if l.id == excluded_link_id {
            return false;
        }
        let Some(res) = graph.resolve_link(l.id) else {
            return false;
        };
        matcher_matches_endpoint(src_matcher, res.output_node, res.output_port)
            && matcher_matches_endpoint(dst_matcher, res.input_node, res.input_port)
    })
}

/// Promítne ruční rozpojení drátu v Patchbayi do konfigurace (`rules.toml`):
/// 1) vypne/odstraní případnou kolidující `[[route]]`,
/// 2) volitelně zapíše/zapne trvalé `[[deny]]` pravidlo, aby WirePlumber drát po restartu znovu nespojil.
pub fn record_manual_disconnect(
    cfg: &mut Config,
    out_node: &NodeInfo,
    out_port: &PortInfo,
    in_node: &NodeInfo,
    in_port: &PortInfo,
    add_deny_rule: bool,
) -> DisconnectPersistResult {
    let (Some(src_matcher), Some(dst_matcher)) = (
        endpoint_matcher(out_node, out_port),
        endpoint_matcher(in_node, in_port),
    ) else {
        return DisconnectPersistResult::NoChange;
    };

    let mut changed = false;
    let mut i = 0;
    while i < cfg.route.len() {
        let r = &mut cfg.route[i];
        let matches = r.enabled
            && matcher_matches_endpoint(&r.source, Some(out_node), Some(out_port))
            && matcher_matches_endpoint(&r.target, Some(in_node), Some(in_port));
        if matches {
            changed = true;
            if r.name.starts_with("Spojeno:")
                || (r.source.port_name.is_some() && r.target.port_name.is_some())
            {
                cfg.route.remove(i);
                continue;
            }
            r.enabled = false;
        }
        i += 1;
    }

    if !add_deny_rule {
        return if changed {
            DisconnectPersistResult::RemovedRouteOnly
        } else {
            DisconnectPersistResult::NoChange
        };
    }

    let already_denied = cfg.deny.iter().any(|rule| {
        rule.enabled
            && matcher_matches_endpoint(&rule.source, Some(out_node), Some(out_port))
            && matcher_matches_endpoint(&rule.target, Some(in_node), Some(in_port))
    });
    if already_denied {
        return if changed {
            DisconnectPersistResult::SavedDenyRule
        } else {
            DisconnectPersistResult::NoChange
        };
    }

    if let Some(disabled_exact) = cfg
        .deny
        .iter_mut()
        .find(|rule| !rule.enabled && rule.source == src_matcher && rule.target == dst_matcher)
    {
        disabled_exact.enabled = true;
        return DisconnectPersistResult::SavedDenyRule;
    }

    let src_port_lbl = out_port.port_name.as_deref().unwrap_or("out");
    let dst_port_lbl = in_port.port_name.as_deref().unwrap_or("in");
    cfg.deny.push(DenyRule {
        name: format!(
            "Odpojeno: {} ({src_port_lbl}) -> {} ({dst_port_lbl})",
            out_node.display_label(),
            in_node.display_label()
        ),
        enabled: true,
        source: src_matcher,
        target: dst_matcher,
    });
    DisconnectPersistResult::SavedDenyRule
}

/// Promítne ruční spojení drátu v Patchbayi do konfigurace (`rules.toml`):
/// 1) odblokuje kolidující `[[deny]]` pravidlo,
/// 2) uloží neexkluzivní `[[route]]` (`exclusive = false`), aby se spojení obnovilo i po restartu.
pub fn record_manual_connect(
    cfg: &mut Config,
    out_node: &NodeInfo,
    out_port: &PortInfo,
    in_node: &NodeInfo,
    in_port: &PortInfo,
) -> bool {
    let (Some(src_matcher), Some(dst_matcher)) = (
        endpoint_matcher(out_node, out_port),
        endpoint_matcher(in_node, in_port),
    ) else {
        return false;
    };

    let mut changed = false;
    let mut i = 0;
    while i < cfg.deny.len() {
        let rule = &mut cfg.deny[i];
        let matches = rule.enabled
            && matcher_matches_endpoint(&rule.source, Some(out_node), Some(out_port))
            && matcher_matches_endpoint(&rule.target, Some(in_node), Some(in_port));
        if matches {
            changed = true;
            if rule.name.starts_with("Odpojeno:")
                || (rule.source.port_name.is_some() && rule.target.port_name.is_some())
            {
                cfg.deny.remove(i);
                continue;
            }
            rule.enabled = false;
        }
        i += 1;
    }

    for rule in &mut cfg.route {
        if rule.enabled
            && rule.exclusive
            && matcher_matches_endpoint(&rule.source, Some(out_node), Some(out_port))
            && !matcher_matches_endpoint(&rule.target, Some(in_node), Some(in_port))
        {
            rule.exclusive = false;
            changed = true;
        }
    }

    let already_routed = cfg.route.iter().any(|rule| {
        rule.enabled
            && matcher_matches_endpoint(&rule.source, Some(out_node), Some(out_port))
            && matcher_matches_endpoint(&rule.target, Some(in_node), Some(in_port))
    });
    if already_routed {
        return changed;
    }

    if let Some(disabled_exact) = cfg
        .route
        .iter_mut()
        .find(|rule| !rule.enabled && rule.source == src_matcher && rule.target == dst_matcher)
    {
        disabled_exact.enabled = true;
        disabled_exact.exclusive = false;
        return true;
    }

    let src_port_lbl = out_port.port_name.as_deref().unwrap_or("out");
    let dst_port_lbl = in_port.port_name.as_deref().unwrap_or("in");
    cfg.route.push(RouteRule {
        name: format!(
            "Spojeno: {} ({src_port_lbl}) -> {} ({dst_port_lbl})",
            out_node.display_label(),
            in_node.display_label()
        ),
        enabled: true,
        exclusive: false,
        source: src_matcher,
        target: dst_matcher,
    });
    true
}

fn has_matching_link_or_in_flight(
    rule: &RouteRule,
    graph: &AudioGraph,
    in_flight_pairs: &HashSet<(u32, u32)>,
) -> bool {
    let live_match = graph.links().any(|link| {
        graph.resolve_link(link.id).is_some_and(|resolved| {
            matcher_matches_endpoint(&rule.source, resolved.output_node, resolved.output_port)
                && matcher_matches_endpoint(&rule.target, resolved.input_node, resolved.input_port)
        })
    });
    if live_match {
        return true;
    }

    in_flight_pairs.iter().any(|&(out_port_id, in_port_id)| {
        let Some(out_port) = graph.port(out_port_id) else {
            return false;
        };
        let Some(in_port) = graph.port(in_port_id) else {
            return false;
        };
        let out_node = graph.node(out_port.node_id);
        let in_node = graph.node(in_port.node_id);
        matcher_matches_endpoint(&rule.source, out_node, Some(out_port))
            && matcher_matches_endpoint(&rule.target, in_node, Some(in_port))
    })
}

fn filtered_ports<'a>(
    graph: &'a AudioGraph,
    node_id: u32,
    direction: PortDirection,
    matcher: &NodeMatcher,
) -> Vec<&'a PortInfo> {
    graph
        .ports_for_node(node_id, direction)
        .into_iter()
        .filter(|port| matches_opt(&matcher.port_name, port.port_name.as_deref()))
        .collect()
}

fn is_link_on_rule_target(
    link: &LinkInfo,
    graph: &AudioGraph,
    target_matcher: &NodeMatcher,
) -> bool {
    let target_node = graph.node(link.input_node_id);
    let target_port = graph.port(link.input_port_id);
    matcher_matches_endpoint(target_matcher, target_node, target_port)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CanonicalChannel {
    FrontLeft,
    FrontRight,
    FrontCenter,
    Lfe,
    RearLeft,
    RearRight,
    SideLeft,
    SideRight,
    Mono,
    Named(String),
}

fn port_channel(port: &PortInfo) -> Option<CanonicalChannel> {
    let raw = port
        .channel
        .as_deref()
        .filter(|c| !c.trim().is_empty())
        .or_else(|| {
            port.port_name
                .as_deref()
                .and_then(|name| name.rsplit('_').next())
        })?;

    let upper = raw.trim().to_ascii_uppercase();
    let ch = match upper.as_str() {
        "FL" | "L" | "LEFT" | "AUX0" => CanonicalChannel::FrontLeft,
        "FR" | "R" | "RIGHT" | "AUX1" => CanonicalChannel::FrontRight,
        "FC" | "C" | "CENTER" | "AUX2" => CanonicalChannel::FrontCenter,
        "LFE" | "SUB" => CanonicalChannel::Lfe,
        "RL" | "BL" => CanonicalChannel::RearLeft,
        "RR" | "BR" => CanonicalChannel::RearRight,
        "SL" => CanonicalChannel::SideLeft,
        "SR" => CanonicalChannel::SideRight,
        "MONO" | "M" => CanonicalChannel::Mono,
        other => CanonicalChannel::Named(other.to_string()),
    };
    Some(ch)
}

fn pair_ports<'a>(
    out_ports: &[&'a PortInfo],
    in_ports: &[&'a PortInfo],
) -> Vec<(&'a PortInfo, &'a PortInfo)> {
    if out_ports.len() == 1
        && port_channel(out_ports[0]) == Some(CanonicalChannel::Mono)
        && in_ports.len() > 1
    {
        return in_ports
            .iter()
            .filter(|in_p| {
                matches!(
                    port_channel(in_p),
                    Some(CanonicalChannel::FrontLeft | CanonicalChannel::FrontRight)
                )
            })
            .map(|&in_p| (out_ports[0], in_p))
            .collect();
    }

    let mut pairs = Vec::new();
    let mut used_in = HashSet::new();

    for &out_p in out_ports {
        let Some(out_ch) = port_channel(out_p) else {
            continue;
        };
        if let Some(&in_p) = in_ports
            .iter()
            .find(|&&p| !used_in.contains(&p.id) && port_channel(p).as_ref() == Some(&out_ch))
        {
            used_in.insert(in_p.id);
            pairs.push((out_p, in_p));
        }
    }

    if !pairs.is_empty() {
        return pairs;
    }

    out_ports
        .iter()
        .copied()
        .zip(in_ports.iter().copied())
        .collect()
}

#[must_use]
pub fn matcher_matches_node(matcher: &NodeMatcher, node: &NodeInfo) -> bool {
    if matcher.is_empty() {
        return false;
    }
    matches_opt(&matcher.node_name, node.node_name.as_deref())
        && matches_opt(&matcher.application_name, node.application_name.as_deref())
        && matches_opt(&matcher.media_class, node.media_class.as_deref())
}

#[must_use]
pub fn matcher_matches_endpoint(
    matcher: &NodeMatcher,
    node: Option<&NodeInfo>,
    port: Option<&PortInfo>,
) -> bool {
    if matcher.is_empty() {
        return false;
    }

    let needs_node = matcher.node_name.is_some()
        || matcher.application_name.is_some()
        || matcher.media_class.is_some();

    if needs_node {
        let Some(node) = node else {
            return false;
        };
        if !matches_opt(&matcher.node_name, node.node_name.as_deref())
            || !matches_opt(&matcher.application_name, node.application_name.as_deref())
            || !matches_opt(&matcher.media_class, node.media_class.as_deref())
        {
            return false;
        }
    }

    if matcher.port_name.is_some() {
        let Some(port) = port else {
            return false;
        };
        if !matches_opt(&matcher.port_name, port.port_name.as_deref()) {
            return false;
        }
    }

    true
}

fn matches_opt(pattern: &Option<String>, value: Option<&str>) -> bool {
    match pattern {
        None => true,
        Some(pat) => match value {
            Some(val) => wildcard_match_ci(pat, val),
            None => false,
        },
    }
}

#[must_use]
pub fn wildcard_match_ci(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().flat_map(char::to_lowercase).collect();
    let t: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();

    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }

    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{DspConfig, DspProfileRule};

    fn make_graph_with_nodes() -> AudioGraph {
        let mut graph = AudioGraph::new();
        graph.upsert_node(NodeInfo {
            id: 100,
            node_name: Some("Firefox".into()),
            node_description: None,
            application_name: Some("Firefox".into()),
            media_class: Some("Stream/Output/Audio".into()),
            node_latency: None,
            node_rate: None,
        });
        graph.upsert_port(PortInfo {
            id: 101,
            node_id: 100,
            port_name: Some("output_FL".into()),
            direction: PortDirection::Output,
            channel: Some("FL".into()),
        });
        graph.upsert_port(PortInfo {
            id: 102,
            node_id: 100,
            port_name: Some("output_FR".into()),
            direction: PortDirection::Output,
            channel: Some("FR".into()),
        });

        graph.upsert_node(NodeInfo {
            id: 200,
            node_name: Some("crimp_mix".into()),
            node_description: Some("Crimp Mix".into()),
            application_name: None,
            media_class: Some("Audio/Sink".into()),
            node_latency: None,
            node_rate: None,
        });
        graph.upsert_port(PortInfo {
            id: 201,
            node_id: 200,
            port_name: Some("playback_FL".into()),
            direction: PortDirection::Input,
            channel: Some("FL".into()),
        });
        graph.upsert_port(PortInfo {
            id: 202,
            node_id: 200,
            port_name: Some("playback_FR".into()),
            direction: PortDirection::Input,
            channel: Some("FR".into()),
        });

        graph.upsert_node(NodeInfo {
            id: 300,
            node_name: Some("alsa_output.pci-analog".into()),
            node_description: None,
            application_name: None,
            media_class: Some("Audio/Sink".into()),
            node_latency: None,
            node_rate: None,
        });
        graph.upsert_port(PortInfo {
            id: 301,
            node_id: 300,
            port_name: Some("playback_FL".into()),
            direction: PortDirection::Input,
            channel: Some("FL".into()),
        });

        graph
    }

    #[test]
    fn route_plans_stereo_links_and_drops_competing_wireplumber_link() {
        let mut graph = make_graph_with_nodes();
        graph.upsert_link(LinkInfo {
            id: 900,
            output_node_id: 100,
            output_port_id: 101,
            input_node_id: 300,
            input_port_id: 301,
        });

        let cfg = Config {
            route: vec![RouteRule {
                name: "Firefox to crimp_mix".into(),
                enabled: true,
                exclusive: true,
                source: NodeMatcher {
                    application_name: Some("Firefox".into()),
                    ..Default::default()
                },
                target: NodeMatcher {
                    node_name: Some("crimp_mix".into()),
                    ..Default::default()
                },
            }],
            ..Default::default()
        };

        let engine = RuleEngine::new(cfg);
        let actions = engine.plan_routes(&graph);

        assert_eq!(actions.len(), 3);
        assert!(actions.contains(&RouteAction::DestroyCompetingLink {
            link_id: 900,
            rule_name: "Firefox to crimp_mix".into(),
        }));
    }

    #[test]
    fn deny_rule_prevents_route_create_loop() {
        let graph = make_graph_with_nodes();
        let cfg = Config {
            deny: vec![DenyRule {
                name: "Hard block".into(),
                enabled: true,
                source: NodeMatcher {
                    application_name: Some("Firefox".into()),
                    ..Default::default()
                },
                target: NodeMatcher {
                    node_name: Some("crimp_mix".into()),
                    ..Default::default()
                },
            }],
            route: vec![RouteRule {
                name: "Conflicting".into(),
                enabled: true,
                exclusive: true,
                source: NodeMatcher {
                    application_name: Some("Firefox".into()),
                    ..Default::default()
                },
                target: NodeMatcher {
                    node_name: Some("crimp_mix".into()),
                    ..Default::default()
                },
            }],
            ..Default::default()
        };

        let engine = RuleEngine::new(cfg);
        assert!(engine.plan_routes(&graph).is_empty());
    }

    #[test]
    fn dsp_profile_priority_and_override() {
        let mut graph = make_graph_with_nodes();
        graph.upsert_node(NodeInfo {
            id: 400,
            node_name: Some("REAPER".into()),
            node_description: None,
            application_name: Some("REAPER".into()),
            media_class: Some("Stream/Output/Audio".into()),
            node_latency: None,
            node_rate: None,
        });

        let cfg = Config {
            dsp: DspConfig {
                default_quantum: Some(1024),
                default_rate: Some(48000),
            },
            dsp_profile: vec![DspProfileRule {
                name: "Studio".into(),
                enabled: true,
                priority: 100,
                source: NodeMatcher {
                    application_name: Some("REAPER".into()),
                    ..Default::default()
                },
                quantum: Some(64),
                rate: Some(96000),
            }],
            ..Default::default()
        };

        let engine = RuleEngine::new(cfg);
        let dsp = engine.evaluate_dsp(&graph, None, None);
        assert_eq!((dsp.quantum, dsp.rate), (Some(64), Some(96000)));
    }

    #[test]
    fn resolves_custom_node_aliases_distinguishing_media_class() {
        let cfg = Config {
            alias: vec![
                crate::config::AliasRule {
                    matcher: NodeMatcher {
                        node_name: Some("java".into()),
                        media_class: Some("Stream/Output/Audio".into()),
                        ..Default::default()
                    },
                    display_name: "Minecraft (Zvuk)".into(),
                },
                crate::config::AliasRule {
                    matcher: NodeMatcher {
                        node_name: Some("java".into()),
                        media_class: Some("Stream/Input/Audio".into()),
                        ..Default::default()
                    },
                    display_name: "Minecraft (Mic)".into(),
                },
            ],
            ..Default::default()
        };
        let engine = RuleEngine::new(cfg);

        let mc_out = NodeInfo {
            id: 1,
            node_name: Some("java".into()),
            node_description: None,
            application_name: None,
            media_class: Some("Stream/Output/Audio".into()),
            node_latency: None,
            node_rate: None,
        };
        let mc_in = NodeInfo {
            id: 2,
            media_class: Some("Stream/Input/Audio".into()),
            ..mc_out.clone()
        };

        assert_eq!(
            engine.resolve_alias(&mc_out).as_deref(),
            Some("Minecraft (Zvuk)")
        );
        assert_eq!(
            engine.resolve_alias(&mc_in).as_deref(),
            Some("Minecraft (Mic)")
        );
    }

    #[test]
    fn manual_disconnect_and_reconnect_persist_cleanly() {
        let mut graph = AudioGraph::new();
        let out_node = NodeInfo {
            id: 1,
            node_name: Some("OBS-Monitor".into()),
            node_description: None,
            application_name: Some("OBS".into()),
            media_class: Some("Stream/Output/Audio".into()),
            node_latency: None,
            node_rate: None,
        };
        let out_port = PortInfo {
            id: 11,
            node_id: 1,
            port_name: Some("output_FL".into()),
            direction: PortDirection::Output,
            channel: Some("FL".into()),
        };
        let in_node = NodeInfo {
            id: 2,
            node_name: Some("alsa_output.test".into()),
            node_description: None,
            application_name: None,
            media_class: Some("Audio/Sink".into()),
            node_latency: None,
            node_rate: None,
        };
        let in_port = PortInfo {
            id: 21,
            node_id: 2,
            port_name: Some("playback_FL".into()),
            direction: PortDirection::Input,
            channel: Some("FL".into()),
        };
        graph.upsert_node(out_node.clone());
        graph.upsert_port(out_port.clone());
        graph.upsert_node(in_node.clone());
        graph.upsert_port(in_port.clone());
        graph.upsert_link(LinkInfo {
            id: 50,
            output_node_id: 1,
            output_port_id: 11,
            input_node_id: 2,
            input_port_id: 21,
        });

        let src_m = endpoint_matcher(&out_node, &out_port).expect("src matcher");
        let dst_m = endpoint_matcher(&in_node, &in_port).expect("dst matcher");
        assert!(!has_other_matching_link(&graph, 50, &src_m, &dst_m));

        let mut cfg = Config::default();
        assert_eq!(
            record_manual_disconnect(&mut cfg, &out_node, &out_port, &in_node, &in_port, true),
            DisconnectPersistResult::SavedDenyRule
        );
        assert_eq!(cfg.deny.len(), 1);

        let engine = RuleEngine::new(cfg.clone());
        assert!(
            engine
                .find_deny_for_endpoints(
                    Some(&out_node),
                    Some(&out_port),
                    Some(&in_node),
                    Some(&in_port)
                )
                .is_some()
        );

        assert!(record_manual_connect(
            &mut cfg, &out_node, &out_port, &in_node, &in_port
        ));
        assert!(cfg.deny.is_empty());
        assert_eq!(cfg.route.len(), 1);
        assert!(!cfg.route[0].exclusive);
    }

    #[test]
    fn route_connects_all_matching_target_streams() {
        let mut graph = AudioGraph::new();
        graph.upsert_node(NodeInfo {
            id: 1,
            node_name: Some("alsa_input.usb-HyperX".into()),
            node_description: None,
            application_name: None,
            media_class: Some("Audio/Source".into()),
            node_latency: None,
            node_rate: None,
        });
        graph.upsert_port(PortInfo {
            id: 11,
            node_id: 1,
            port_name: Some("capture_FL".into()),
            direction: PortDirection::Output,
            channel: Some("FL".into()),
        });

        for (node_id, port_id) in [(2u32, 21u32), (3u32, 31u32)] {
            graph.upsert_node(NodeInfo {
                id: node_id,
                node_name: Some("cs2".into()),
                node_description: None,
                application_name: Some("cs2".into()),
                media_class: Some("Stream/Input/Audio".into()),
                node_latency: None,
                node_rate: None,
            });
            graph.upsert_port(PortInfo {
                id: port_id,
                node_id,
                port_name: Some("input_FL".into()),
                direction: PortDirection::Input,
                channel: Some("FL".into()),
            });
        }

        let cfg = Config {
            route: vec![RouteRule {
                name: "Mic to CS2".into(),
                enabled: true,
                exclusive: false,
                source: NodeMatcher {
                    node_name: Some("alsa_input.usb-HyperX".into()),
                    ..Default::default()
                },
                target: NodeMatcher {
                    application_name: Some("cs2".into()),
                    ..Default::default()
                },
            }],
            ..Default::default()
        };

        let engine = RuleEngine::new(cfg);
        let actions = engine.plan_routes(&graph);
        assert_eq!(actions.len(), 2);
    }

    #[test]
    fn manual_point_to_point_route_does_not_spray_to_sibling_streams() {
        let mut graph = AudioGraph::new();
        let src_node = NodeInfo {
            id: 118,
            node_name: Some("vesktop".into()),
            node_description: None,
            application_name: Some("vesktop".into()),
            media_class: Some("Stream/Output/Audio".into()),
            node_latency: None,
            node_rate: None,
        };
        let src_port = PortInfo {
            id: 1181,
            node_id: 118,
            port_name: Some("output_FL".into()),
            direction: PortDirection::Output,
            channel: Some("FL".into()),
        };
        graph.upsert_node(src_node.clone());
        graph.upsert_port(src_port.clone());

        let obs_88 = NodeInfo {
            id: 88,
            node_name: Some("OBS".into()),
            node_description: None,
            application_name: Some("OBS".into()),
            media_class: Some("Stream/Input/Audio".into()),
            node_latency: None,
            node_rate: None,
        };
        let obs_88_port = PortInfo {
            id: 881,
            node_id: 88,
            port_name: Some("input_FL".into()),
            direction: PortDirection::Input,
            channel: Some("FL".into()),
        };
        let obs_101 = NodeInfo {
            id: 101,
            node_name: Some("OBS".into()),
            node_description: None,
            application_name: Some("OBS".into()),
            media_class: Some("Stream/Input/Audio".into()),
            node_latency: None,
            node_rate: None,
        };
        let obs_101_port = PortInfo {
            id: 1011,
            node_id: 101,
            port_name: Some("input_FL".into()),
            direction: PortDirection::Input,
            channel: Some("FL".into()),
        };
        graph.upsert_node(obs_88);
        graph.upsert_port(obs_88_port);
        graph.upsert_node(obs_101.clone());
        graph.upsert_port(obs_101_port.clone());

        let mut cfg = Config::default();
        assert!(record_manual_connect(
            &mut cfg,
            &src_node,
            &src_port,
            &obs_101,
            &obs_101_port
        ));

        let engine = RuleEngine::new(cfg);
        let mut in_flight = HashSet::new();
        in_flight.insert((1181u32, 1011u32));

        // Kdyz uz je 118 -> 101 v in-flight / spojene, nesmi se pripojit sibling OBS #88.
        let actions = engine.plan_routes_with_in_flight(&graph, &in_flight);
        assert!(actions.is_empty());

        // I po restartu (bez existujiciho linku) se pripoji nanejvys jeden par, ne vsechny sibling streamy.
        let fresh_actions = engine.plan_routes(&graph);
        assert_eq!(fresh_actions.len(), 1);
    }

    #[test]
    fn manual_connect_downgrades_conflicting_exclusive_route_and_protects_tee_link() {
        let mut graph = AudioGraph::new();
        let src = NodeInfo {
            id: 84,
            node_name: Some("java".into()),
            node_description: None,
            application_name: Some("java".into()),
            media_class: Some("Stream/Output/Audio".into()),
            node_latency: None,
            node_rate: None,
        };
        let src_fl = PortInfo {
            id: 841,
            node_id: 84,
            port_name: Some("output_FL".into()),
            direction: PortDirection::Output,
            channel: Some("FL".into()),
        };
        let speakers = NodeInfo {
            id: 53,
            node_name: Some("alsa_output.pci".into()),
            node_description: None,
            application_name: None,
            media_class: Some("Audio/Sink".into()),
            node_latency: None,
            node_rate: None,
        };
        let speakers_fl = PortInfo {
            id: 531,
            node_id: 53,
            port_name: Some("playback_FL".into()),
            direction: PortDirection::Input,
            channel: Some("FL".into()),
        };
        let obs = NodeInfo {
            id: 101,
            node_name: Some("OBS".into()),
            node_description: None,
            application_name: Some("OBS".into()),
            media_class: Some("Stream/Input/Audio".into()),
            node_latency: None,
            node_rate: None,
        };
        let obs_fl = PortInfo {
            id: 1011,
            node_id: 101,
            port_name: Some("input_FL".into()),
            direction: PortDirection::Input,
            channel: Some("FL".into()),
        };
        graph.upsert_node(src.clone());
        graph.upsert_port(src_fl.clone());
        graph.upsert_node(speakers.clone());
        graph.upsert_port(speakers_fl.clone());
        graph.upsert_node(obs.clone());
        graph.upsert_port(obs_fl.clone());
        graph.upsert_link(LinkInfo {
            id: 9001,
            output_node_id: 84,
            output_port_id: 841,
            input_node_id: 53,
            input_port_id: 531,
        });
        graph.upsert_link(LinkInfo {
            id: 9002,
            output_node_id: 84,
            output_port_id: 841,
            input_node_id: 101,
            input_port_id: 1011,
        });

        let mut cfg = Config {
            route: vec![RouteRule {
                name: "Route java -> Repro".into(),
                enabled: true,
                exclusive: true,
                source: NodeMatcher {
                    application_name: Some("java".into()),
                    ..Default::default()
                },
                target: NodeMatcher {
                    node_name: Some("alsa_output.pci".into()),
                    ..Default::default()
                },
            }],
            ..Default::default()
        };

        // Dokud je prvni routa exclusive = true a zadna druha routa neexistuje, engine hlasi konflikt
        let before_engine = RuleEngine::new(cfg.clone());
        assert!(
            before_engine
                .find_conflicting_exclusive_route(
                    Some(&src),
                    Some(&src_fl),
                    Some(&obs),
                    Some(&obs_fl),
                )
                .is_some()
        );

        // Pokud jsou obe routy zapnute i s exclusive = true (napr. rucni uprava rules.toml),
        // exkluzivni pravidlo nesmi rozbit drat povoleny jinym zapnutym pravidlem.
        let mut two_routes_cfg = cfg.clone();
        two_routes_cfg.route.push(RouteRule {
            name: "OBS tee".into(),
            enabled: true,
            exclusive: false,
            source: NodeMatcher {
                application_name: Some("java".into()),
                ..Default::default()
            },
            target: NodeMatcher {
                application_name: Some("OBS".into()),
                ..Default::default()
            },
        });
        let two_routes_engine = RuleEngine::new(two_routes_cfg);
        assert!(two_routes_engine.plan_routes(&graph).is_empty());

        // Rucni pripojeni do OBS sunda exclusive = false z kolidujici routy a zachova obe linky
        assert!(record_manual_connect(
            &mut cfg, &src, &src_fl, &obs, &obs_fl
        ));
        assert!(!cfg.route[0].exclusive);
        let after_engine = RuleEngine::new(cfg);
        assert!(after_engine.plan_routes(&graph).is_empty());
    }
}
