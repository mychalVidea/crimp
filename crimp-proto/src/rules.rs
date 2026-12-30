use crate::config::{Config, DenyRule, NodeMatcher, RouteRule};
use crate::graph::{
    AudioGraph, GraphSnapshot, LinkInfo, NodeIdentityRef, NodeInfo, PortDirection, PortInfo,
    ResolvedLink,
};
use std::collections::{BTreeMap, HashSet};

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
        self.evaluate_link_opt_graph(link, None)
    }

    #[must_use]
    pub fn evaluate_link_in_graph(
        &self,
        link: &ResolvedLink<'_>,
        graph: &AudioGraph,
    ) -> DenyAction {
        self.evaluate_link_opt_graph(link, Some(graph))
    }

    fn evaluate_link_opt_graph(
        &self,
        link: &ResolvedLink<'_>,
        graph: Option<&AudioGraph>,
    ) -> DenyAction {
        if let Some(rule) = self.find_matching_deny_opt_graph(
            link.output_node,
            link.output_port,
            link.input_node,
            link.input_port,
            graph,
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
        self.find_matching_deny_opt_graph(output_node, output_port, input_node, input_port, None)
    }

    #[must_use]
    pub fn find_deny_for_endpoints_in_graph(
        &self,
        graph: &AudioGraph,
        output_node: Option<&NodeInfo>,
        output_port: Option<&PortInfo>,
        input_node: Option<&NodeInfo>,
        input_port: Option<&PortInfo>,
    ) -> Option<&DenyRule> {
        self.find_matching_deny_opt_graph(
            output_node,
            output_port,
            input_node,
            input_port,
            Some(graph),
        )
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
        self.find_conflicting_exclusive_route_opt_graph(
            output_node,
            output_port,
            input_node,
            input_port,
            None,
        )
    }

    #[must_use]
    pub fn find_conflicting_exclusive_route_in_graph(
        &self,
        graph: &AudioGraph,
        output_node: Option<&NodeInfo>,
        output_port: Option<&PortInfo>,
        input_node: Option<&NodeInfo>,
        input_port: Option<&PortInfo>,
    ) -> Option<&RouteRule> {
        self.find_conflicting_exclusive_route_opt_graph(
            output_node,
            output_port,
            input_node,
            input_port,
            Some(graph),
        )
    }

    fn find_conflicting_exclusive_route_opt_graph(
        &self,
        output_node: Option<&NodeInfo>,
        output_port: Option<&PortInfo>,
        input_node: Option<&NodeInfo>,
        input_port: Option<&PortInfo>,
        graph: Option<&AudioGraph>,
    ) -> Option<&RouteRule> {
        self.config
            .route
            .iter()
            .filter(|rule| rule.enabled && rule.exclusive)
            .find(|rule| {
                matcher_matches_endpoint_opt_graph(&rule.source, output_node, output_port, graph)
                    && !matcher_matches_endpoint_opt_graph(
                        &rule.target,
                        input_node,
                        input_port,
                        graph,
                    )
            })
    }

    /// Vrátí název zapnutého `[[route]]` pravidla, které odpovídá existujícímu linku.
    #[must_use]
    pub fn matching_route_for_link(&self, link: &ResolvedLink<'_>) -> Option<String> {
        self.matching_route_for_link_opt_graph(link, None)
    }

    #[must_use]
    pub fn matching_route_for_link_in_graph(
        &self,
        link: &ResolvedLink<'_>,
        graph: &AudioGraph,
    ) -> Option<String> {
        self.matching_route_for_link_opt_graph(link, Some(graph))
    }

    fn matching_route_for_link_opt_graph(
        &self,
        link: &ResolvedLink<'_>,
        graph: Option<&AudioGraph>,
    ) -> Option<String> {
        self.config
            .route
            .iter()
            .filter(|rule| rule.enabled)
            .find(|rule| {
                matcher_matches_endpoint_opt_graph(
                    &rule.source,
                    link.output_node,
                    link.output_port,
                    graph,
                ) && matcher_matches_endpoint_opt_graph(
                    &rule.target,
                    link.input_node,
                    link.input_port,
                    graph,
                )
            })
            .map(|rule| rule.name.clone())
    }

    /// Vrátí uživatelský alias uzlu, pokud odpovídá některému pravidlu `[[alias]]`.
    #[must_use]
    pub fn resolve_alias(&self, node: &NodeInfo) -> Option<String> {
        self.config
            .alias
            .iter()
            .filter(|a| a.matcher.instance.is_none())
            .rfind(|a| matcher_matches_node(&a.matcher, node))
            .map(|a| a.display_name.clone())
    }

    /// Vrátí uživatelský alias uzlu v kontextu grafu (upřednostní pravidla s konkrétní `instance`).
    #[must_use]
    pub fn resolve_alias_in_graph(&self, node: &NodeInfo, graph: &AudioGraph) -> Option<String> {
        self.config
            .alias
            .iter()
            .filter(|a| a.matcher.instance.is_some())
            .rfind(|a| matcher_matches_node_in_graph(&a.matcher, node, graph))
            .or_else(|| {
                self.config
                    .alias
                    .iter()
                    .filter(|a| a.matcher.instance.is_none())
                    .rfind(|a| matcher_matches_node_in_graph(&a.matcher, node, graph))
            })
            .map(|a| a.display_name.clone())
    }

    fn find_matching_deny_opt_graph(
        &self,
        output_node: Option<&NodeInfo>,
        output_port: Option<&PortInfo>,
        input_node: Option<&NodeInfo>,
        input_port: Option<&PortInfo>,
        graph: Option<&AudioGraph>,
    ) -> Option<&DenyRule> {
        self.config
            .deny
            .iter()
            .filter(|rule| rule.enabled)
            .find(|rule| {
                matcher_matches_endpoint_opt_graph(&rule.source, output_node, output_port, graph)
                    && matcher_matches_endpoint_opt_graph(
                        &rule.target,
                        input_node,
                        input_port,
                        graph,
                    )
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
            .filter(|node| matcher_matches_node_in_graph(&rule.target, node, graph))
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
            if !matcher_matches_node_in_graph(&rule.source, source_node, graph) {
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
                        .find_matching_deny_opt_graph(
                            Some(source_node),
                            Some(out_port),
                            Some(target_node),
                            Some(in_port),
                            Some(graph),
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
                                    && matcher_matches_endpoint_in_graph(
                                        &other.source,
                                        res.output_node,
                                        res.output_port,
                                        graph,
                                    )
                                    && matcher_matches_endpoint_in_graph(
                                        &other.target,
                                        res.input_node,
                                        res.input_port,
                                        graph,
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
                    .any(|node| matcher_matches_node_in_graph(&profile.source, node, graph))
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

fn non_empty_owned(val: Option<&str>) -> Option<String> {
    val.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Spočítá 0-based pořadí uzlu mezi všemi uzly se stejnými identifikačními vlastnostmi
/// (seřazeno podle `id`) a celkový počet takových sourozenců.
#[must_use]
pub fn node_instance_position<'a>(
    target: NodeIdentityRef<'a>,
    all_nodes: impl Iterator<Item = NodeIdentityRef<'a>>,
) -> Option<(usize, usize)> {
    let mut group: Vec<u32> = all_nodes
        .filter(|cand| target.same_base_identity(cand))
        .map(|cand| cand.id)
        .collect();
    group.sort_unstable();
    group.dedup();
    let idx = group.iter().position(|&id| id == target.id)?;
    Some((idx, group.len()))
}

/// Vytvoří přesný `NodeMatcher` pro konkrétní uzel s využitím stabilních metadat PipeWire
/// (`node_description`, `node_nick`, `media_name`, `process_binary`, `target_object`).
/// `instance` se nastaví **pouze** tehdy, když v grafu existují alespoň dva uzly se zcela identickou
/// sadou těchto vlastností (`count > 1`).
#[must_use]
pub fn exact_node_matcher_for_identities<'a>(
    target: NodeIdentityRef<'a>,
    all_nodes: impl Iterator<Item = NodeIdentityRef<'a>>,
    port_name: Option<&str>,
) -> Option<NodeMatcher> {
    let instance = node_instance_position(target, all_nodes)
        .and_then(|(idx, count)| (count > 1).then_some(idx));
    let matcher = NodeMatcher {
        node_name: non_empty_owned(target.node_name),
        node_description: non_empty_owned(target.node_description),
        node_nick: non_empty_owned(target.node_nick),
        application_name: non_empty_owned(target.application_name),
        media_name: non_empty_owned(target.media_name),
        process_binary: non_empty_owned(target.process_binary),
        target_object: non_empty_owned(target.target_object),
        media_class: non_empty_owned(target.media_class),
        port_name: non_empty_owned(port_name),
        instance,
    };
    (!matcher.is_empty()).then_some(matcher)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RulesCleanupSummary {
    pub removed_duplicate_routes: usize,
    pub removed_duplicate_denies: usize,
    pub removed_disabled_auto_rules: usize,
    pub removed_stale_hardware_rules: usize,
}

impl RulesCleanupSummary {
    #[must_use]
    pub fn total_removed(&self) -> usize {
        self.removed_duplicate_routes
            + self.removed_duplicate_denies
            + self.removed_disabled_auto_rules
            + self.removed_stale_hardware_rules
    }
}

fn is_concrete_hardware_node_name(name: Option<&str>) -> bool {
    let Some(name) = name.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    if name.contains('*') || name.contains('?') {
        return false;
    }
    name.starts_with("alsa_output.")
        || name.starts_with("alsa_input.")
        || name.starts_with("bluez_")
}

fn matcher_references_missing_hw(matcher: &NodeMatcher, live_node_names: &HashSet<String>) -> bool {
    is_concrete_hardware_node_name(matcher.node_name.as_deref())
        && matcher
            .node_name
            .as_deref()
            .is_some_and(|name| !live_node_names.contains(name.trim()))
}

fn is_auto_route_name(name: &str) -> bool {
    name.starts_with("Spojeno:")
}

fn is_auto_deny_name(name: &str) -> bool {
    name.starts_with("Odpojeno:")
}

/// Vyčistí duplicity, vypnutá automatická pravidla (`Spojeno:` / `Odpojeno:`)
/// a volitelně i pravidla odkazující na konkrétní odpojená HW zařízení (`alsa_*`, `bluez_*`).
pub fn cleanup_rules_with_nodes(
    cfg: &mut Config,
    live_node_names: Option<&HashSet<String>>,
) -> RulesCleanupSummary {
    let mut summary = RulesCleanupSummary::default();

    // 1. Odstranit vypnutá automatická pravidla
    let before_route = cfg.route.len();
    cfg.route
        .retain(|r| r.enabled || !is_auto_route_name(&r.name));
    summary.removed_disabled_auto_rules += before_route - cfg.route.len();

    let before_deny = cfg.deny.len();
    cfg.deny
        .retain(|r| r.enabled || !is_auto_deny_name(&r.name));
    summary.removed_disabled_auto_rules += before_deny - cfg.deny.len();

    // 2. Odstranit pravidla na konkrétní neexistující HW zařízení
    if let Some(live) = live_node_names {
        let before_route = cfg.route.len();
        cfg.route.retain(|r| {
            !matcher_references_missing_hw(&r.source, live)
                && !matcher_references_missing_hw(&r.target, live)
        });
        summary.removed_stale_hardware_rules += before_route - cfg.route.len();

        let before_deny = cfg.deny.len();
        cfg.deny.retain(|r| {
            !matcher_references_missing_hw(&r.source, live)
                && !matcher_references_missing_hw(&r.target, live)
        });
        summary.removed_stale_hardware_rules += before_deny - cfg.deny.len();
    }

    // 3. Deduplikace podle přesných matcherů (source, target) — preferuje zapnuté pravidlo
    let mut route_keep: Vec<RouteRule> = Vec::with_capacity(cfg.route.len());
    for rule in cfg.route.drain(..) {
        if let Some(existing) = route_keep
            .iter_mut()
            .find(|e| e.source == rule.source && e.target == rule.target)
        {
            if !existing.enabled && rule.enabled {
                *existing = rule;
            }
            summary.removed_duplicate_routes += 1;
        } else {
            route_keep.push(rule);
        }
    }
    cfg.route = route_keep;

    let mut deny_keep: Vec<DenyRule> = Vec::with_capacity(cfg.deny.len());
    for rule in cfg.deny.drain(..) {
        if let Some(existing) = deny_keep
            .iter_mut()
            .find(|e| e.source == rule.source && e.target == rule.target)
        {
            if !existing.enabled && rule.enabled {
                *existing = rule;
            }
            summary.removed_duplicate_denies += 1;
        } else {
            deny_keep.push(rule);
        }
    }
    cfg.deny = deny_keep;

    summary
}

/// Vrací `true`, pokud jedna strana pravidla spoléhá na `instance = N` a druhá ne,
/// přičemž pravidlo míří na aplikační stream (`Stream/*`).
#[must_use]
pub fn is_asymmetric_instance_rule(source: &NodeMatcher, target: &NodeMatcher) -> bool {
    let touches_stream = source
        .media_class
        .as_deref()
        .is_some_and(|c| c.starts_with("Stream/"))
        || target
            .media_class
            .as_deref()
            .is_some_and(|c| c.starts_with("Stream/"));
    touches_stream && (source.instance.is_some() != target.instance.is_some())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AmbiguousStreamGroup {
    pub label: String,
    pub count: usize,
}

/// Najde skupiny aktivních audio streamů se zcela identickými PipeWire metadaty (`count >= 2`),
/// u kterých může restart aplikace prohodit pořadí (`instance = N`).
#[must_use]
pub fn detect_ambiguous_stream_groups(graph: &GraphSnapshot) -> Vec<AmbiguousStreamGroup> {
    let mut groups: BTreeMap<(String, String, String, String, String, String, String, String), (String, usize)> =
        BTreeMap::new();

    for node in &graph.nodes {
        let id = node.identity();
        if !id.is_stream() {
            continue;
        }
        let key = (
            id.node_name.unwrap_or("").trim().to_string(),
            id.node_description.unwrap_or("").trim().to_string(),
            id.node_nick.unwrap_or("").trim().to_string(),
            id.application_name.unwrap_or("").trim().to_string(),
            id.media_name.unwrap_or("").trim().to_string(),
            id.process_binary.unwrap_or("").trim().to_string(),
            id.target_object.unwrap_or("").trim().to_string(),
            id.media_class.unwrap_or("").trim().to_string(),
        );
        let short_label = id
            .node_name
            .filter(|s| !s.trim().is_empty())
            .or_else(|| id.application_name.filter(|s| !s.trim().is_empty()))
            .unwrap_or(node.label.as_str())
            .trim()
            .to_string();
        let entry = groups.entry(key).or_insert((short_label, 0));
        entry.1 += 1;
    }

    let mut out: Vec<AmbiguousStreamGroup> = groups
        .into_values()
        .filter(|(_, count)| *count >= 2)
        .map(|(label, count)| AmbiguousStreamGroup { label, count })
        .collect();
    out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.label.cmp(&b.label)));
    out
}

/// Vytvoří přesný matcher koncového portu (`node_name` + `application_name` + `media_class` + `port_name`),
/// který přežije restart aplikací i změnu číselných PipeWire ID.
#[must_use]
pub fn endpoint_matcher(node: &NodeInfo, port: &PortInfo) -> Option<NodeMatcher> {
    exact_node_matcher_for_identities(
        node.identity(),
        std::iter::empty(),
        port.port_name.as_deref(),
    )
}

/// Vytvoří přesný matcher koncového portu v kontextu grafu včetně rozlišení instance (`instance`)
/// pro více sourozenců se stejným jménem (např. více OBS streamů).
#[must_use]
pub fn endpoint_matcher_in_graph(
    graph: &AudioGraph,
    node: &NodeInfo,
    port: &PortInfo,
) -> Option<NodeMatcher> {
    exact_node_matcher_for_identities(
        node.identity(),
        graph.nodes().map(NodeInfo::identity),
        port.port_name.as_deref(),
    )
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
        matcher_matches_endpoint_in_graph(src_matcher, res.output_node, res.output_port, graph)
            && matcher_matches_endpoint_in_graph(dst_matcher, res.input_node, res.input_port, graph)
    })
}

fn format_rule_endpoint_label(node: &NodeInfo, matcher: &NodeMatcher) -> String {
    match matcher.instance {
        Some(idx) => format!("{} (#{})", node.display_label(), idx + 1),
        None => node.display_label(),
    }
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
    record_manual_disconnect_opt_graph(
        cfg,
        None,
        out_node,
        out_port,
        in_node,
        in_port,
        add_deny_rule,
    )
}

pub fn record_manual_disconnect_in_graph(
    cfg: &mut Config,
    graph: &AudioGraph,
    out_node: &NodeInfo,
    out_port: &PortInfo,
    in_node: &NodeInfo,
    in_port: &PortInfo,
    add_deny_rule: bool,
) -> DisconnectPersistResult {
    record_manual_disconnect_opt_graph(
        cfg,
        Some(graph),
        out_node,
        out_port,
        in_node,
        in_port,
        add_deny_rule,
    )
}

fn record_manual_disconnect_opt_graph(
    cfg: &mut Config,
    graph: Option<&AudioGraph>,
    out_node: &NodeInfo,
    out_port: &PortInfo,
    in_node: &NodeInfo,
    in_port: &PortInfo,
    add_deny_rule: bool,
) -> DisconnectPersistResult {
    let (Some(src_matcher), Some(dst_matcher)) = (
        graph.map_or_else(
            || endpoint_matcher(out_node, out_port),
            |g| endpoint_matcher_in_graph(g, out_node, out_port),
        ),
        graph.map_or_else(
            || endpoint_matcher(in_node, in_port),
            |g| endpoint_matcher_in_graph(g, in_node, in_port),
        ),
    ) else {
        return DisconnectPersistResult::NoChange;
    };

    let mut changed = false;
    let mut i = 0;
    while i < cfg.route.len() {
        let r = &mut cfg.route[i];
        let is_auto_or_port = r.name.starts_with("Spojeno:")
            || (r.source.port_name.is_some() && r.target.port_name.is_some());
        let matches = matcher_matches_endpoint_opt_graph(
            &r.source,
            Some(out_node),
            Some(out_port),
            graph,
        ) && matcher_matches_endpoint_opt_graph(
            &r.target,
            Some(in_node),
            Some(in_port),
            graph,
        );
        if matches && (r.enabled || is_auto_or_port) {
            changed = true;
            if is_auto_or_port {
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

    // Odstranit případné duplicitní/vypnuté přesné deny záznamy pro stejný pár
    let mut seen_exact = false;
    let mut j = 0;
    while j < cfg.deny.len() {
        if cfg.deny[j].source == src_matcher && cfg.deny[j].target == dst_matcher {
            if !seen_exact {
                seen_exact = true;
                if !cfg.deny[j].enabled {
                    cfg.deny[j].enabled = true;
                    changed = true;
                }
            } else {
                cfg.deny.remove(j);
                changed = true;
                continue;
            }
        }
        j += 1;
    }
    if seen_exact {
        return if changed {
            DisconnectPersistResult::SavedDenyRule
        } else {
            DisconnectPersistResult::NoChange
        };
    }

    let already_denied = cfg.deny.iter().any(|rule| {
        rule.enabled
            && matcher_matches_endpoint_opt_graph(
                &rule.source,
                Some(out_node),
                Some(out_port),
                graph,
            )
            && matcher_matches_endpoint_opt_graph(&rule.target, Some(in_node), Some(in_port), graph)
    });
    if already_denied {
        return if changed {
            DisconnectPersistResult::SavedDenyRule
        } else {
            DisconnectPersistResult::NoChange
        };
    }

    let src_port_lbl = out_port.port_name.as_deref().unwrap_or("out");
    let dst_port_lbl = in_port.port_name.as_deref().unwrap_or("in");
    cfg.deny.push(DenyRule {
        name: format!(
            "Odpojeno: {} ({src_port_lbl}) -> {} ({dst_port_lbl})",
            format_rule_endpoint_label(out_node, &src_matcher),
            format_rule_endpoint_label(in_node, &dst_matcher)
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
    record_manual_connect_opt_graph(cfg, None, out_node, out_port, in_node, in_port)
}

pub fn record_manual_connect_in_graph(
    cfg: &mut Config,
    graph: &AudioGraph,
    out_node: &NodeInfo,
    out_port: &PortInfo,
    in_node: &NodeInfo,
    in_port: &PortInfo,
) -> bool {
    record_manual_connect_opt_graph(cfg, Some(graph), out_node, out_port, in_node, in_port)
}

fn record_manual_connect_opt_graph(
    cfg: &mut Config,
    graph: Option<&AudioGraph>,
    out_node: &NodeInfo,
    out_port: &PortInfo,
    in_node: &NodeInfo,
    in_port: &PortInfo,
) -> bool {
    let (Some(src_matcher), Some(dst_matcher)) = (
        graph.map_or_else(
            || endpoint_matcher(out_node, out_port),
            |g| endpoint_matcher_in_graph(g, out_node, out_port),
        ),
        graph.map_or_else(
            || endpoint_matcher(in_node, in_port),
            |g| endpoint_matcher_in_graph(g, in_node, in_port),
        ),
    ) else {
        return false;
    };

    let mut changed = false;
    let mut i = 0;
    while i < cfg.deny.len() {
        let rule = &mut cfg.deny[i];
        let is_auto_or_port = rule.name.starts_with("Odpojeno:")
            || (rule.source.port_name.is_some() && rule.target.port_name.is_some());
        let matches = matcher_matches_endpoint_opt_graph(
            &rule.source,
            Some(out_node),
            Some(out_port),
            graph,
        ) && matcher_matches_endpoint_opt_graph(
            &rule.target,
            Some(in_node),
            Some(in_port),
            graph,
        );
        if matches && (rule.enabled || is_auto_or_port) {
            changed = true;
            if is_auto_or_port {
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
            && matcher_matches_endpoint_opt_graph(
                &rule.source,
                Some(out_node),
                Some(out_port),
                graph,
            )
            && !matcher_matches_endpoint_opt_graph(
                &rule.target,
                Some(in_node),
                Some(in_port),
                graph,
            )
        {
            rule.exclusive = false;
            changed = true;
        }
    }

    // Deduplikace / reaktivace případných přesných route záznamů pro stejný pár
    let mut seen_exact = false;
    let mut j = 0;
    while j < cfg.route.len() {
        if cfg.route[j].source == src_matcher && cfg.route[j].target == dst_matcher {
            if !seen_exact {
                seen_exact = true;
                if !cfg.route[j].enabled || cfg.route[j].exclusive {
                    cfg.route[j].enabled = true;
                    cfg.route[j].exclusive = false;
                    changed = true;
                }
            } else {
                cfg.route.remove(j);
                changed = true;
                continue;
            }
        }
        j += 1;
    }
    if seen_exact {
        return changed;
    }

    let already_routed = cfg.route.iter().any(|rule| {
        rule.enabled
            && matcher_matches_endpoint_opt_graph(
                &rule.source,
                Some(out_node),
                Some(out_port),
                graph,
            )
            && matcher_matches_endpoint_opt_graph(&rule.target, Some(in_node), Some(in_port), graph)
    });
    if already_routed {
        return changed;
    }

    let src_port_lbl = out_port.port_name.as_deref().unwrap_or("out");
    let dst_port_lbl = in_port.port_name.as_deref().unwrap_or("in");
    cfg.route.push(RouteRule {
        name: format!(
            "Spojeno: {} ({src_port_lbl}) -> {} ({dst_port_lbl})",
            format_rule_endpoint_label(out_node, &src_matcher),
            format_rule_endpoint_label(in_node, &dst_matcher)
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
            matcher_matches_endpoint_in_graph(
                &rule.source,
                resolved.output_node,
                resolved.output_port,
                graph,
            ) && matcher_matches_endpoint_in_graph(
                &rule.target,
                resolved.input_node,
                resolved.input_port,
                graph,
            )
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
        matcher_matches_endpoint_in_graph(&rule.source, out_node, Some(out_port), graph)
            && matcher_matches_endpoint_in_graph(&rule.target, in_node, Some(in_port), graph)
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
    matcher_matches_endpoint_in_graph(target_matcher, target_node, target_port, graph)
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

fn matcher_matches_node_fields(matcher: &NodeMatcher, node: NodeIdentityRef<'_>) -> bool {
    matches_opt(&matcher.node_name, node.node_name)
        && matches_opt(&matcher.node_description, node.node_description)
        && matches_opt(&matcher.node_nick, node.node_nick)
        && matches_opt(&matcher.application_name, node.application_name)
        && matches_opt(&matcher.media_name, node.media_name)
        && matches_opt(&matcher.process_binary, node.process_binary)
        && matches_opt(&matcher.target_object, node.target_object)
        && matches_opt(&matcher.media_class, node.media_class)
}

#[must_use]
pub fn matcher_matches_identity_list<'a>(
    matcher: &NodeMatcher,
    target: NodeIdentityRef<'a>,
    all_nodes: impl Iterator<Item = NodeIdentityRef<'a>>,
) -> bool {
    if matcher.is_empty() || !matcher_matches_node_fields(matcher, target) {
        return false;
    }
    let Some(expected_idx) = matcher.instance else {
        return true;
    };
    let mut matching_ids: Vec<u32> = all_nodes
        .filter(|cand| matcher_matches_node_fields(matcher, *cand))
        .map(|cand| cand.id)
        .collect();
    matching_ids.sort_unstable();
    matching_ids.dedup();
    matching_ids.get(expected_idx).copied() == Some(target.id)
}

#[must_use]
pub fn matcher_matches_node(matcher: &NodeMatcher, node: &NodeInfo) -> bool {
    if matcher.is_empty() {
        return false;
    }
    matcher_matches_node_fields(matcher, node.identity())
}

#[must_use]
pub fn matcher_matches_node_in_graph(
    matcher: &NodeMatcher,
    node: &NodeInfo,
    graph: &AudioGraph,
) -> bool {
    matcher_matches_identity_list(
        matcher,
        node.identity(),
        graph.nodes().map(NodeInfo::identity),
    )
}

#[must_use]
pub fn matcher_matches_endpoint(
    matcher: &NodeMatcher,
    node: Option<&NodeInfo>,
    port: Option<&PortInfo>,
) -> bool {
    matcher_matches_endpoint_opt_graph(matcher, node, port, None)
}

#[must_use]
pub fn matcher_matches_endpoint_in_graph(
    matcher: &NodeMatcher,
    node: Option<&NodeInfo>,
    port: Option<&PortInfo>,
    graph: &AudioGraph,
) -> bool {
    matcher_matches_endpoint_opt_graph(matcher, node, port, Some(graph))
}

fn matcher_matches_endpoint_opt_graph(
    matcher: &NodeMatcher,
    node: Option<&NodeInfo>,
    port: Option<&PortInfo>,
    graph: Option<&AudioGraph>,
) -> bool {
    if matcher.is_empty() {
        return false;
    }

    let needs_node = matcher.node_name.is_some()
        || matcher.node_description.is_some()
        || matcher.node_nick.is_some()
        || matcher.application_name.is_some()
        || matcher.media_name.is_some()
        || matcher.process_binary.is_some()
        || matcher.target_object.is_some()
        || matcher.media_class.is_some()
        || matcher.instance.is_some();

    if needs_node {
        let Some(node) = node else {
            return false;
        };
        let node_ok = match graph {
            Some(g) => matcher_matches_node_in_graph(matcher, node, g),
            None => matcher_matches_node(matcher, node),
        };
        if !node_ok {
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
            node_nick: None,
            application_name: Some("Firefox".into()),
            media_class: Some("Stream/Output/Audio".into()),
            media_name: None,
            process_binary: None,
            target_object: None,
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
            node_nick: None,
            application_name: None,
            media_class: Some("Audio/Sink".into()),
            media_name: None,
            process_binary: None,
            target_object: None,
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
            node_nick: None,
            application_name: None,
            media_class: Some("Audio/Sink".into()),
            media_name: None,
            process_binary: None,
            target_object: None,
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
            node_nick: None,
            application_name: Some("REAPER".into()),
            media_class: Some("Stream/Output/Audio".into()),
            media_name: None,
            process_binary: None,
            target_object: None,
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
            node_nick: None,
            application_name: None,
            media_class: Some("Stream/Output/Audio".into()),
            media_name: None,
            process_binary: None,
            target_object: None,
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
            node_nick: None,
            application_name: Some("OBS".into()),
            media_class: Some("Stream/Output/Audio".into()),
            media_name: None,
            process_binary: None,
            target_object: None,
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
            node_nick: None,
            application_name: None,
            media_class: Some("Audio/Sink".into()),
            media_name: None,
            process_binary: None,
            target_object: None,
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
            node_nick: None,
            application_name: None,
            media_class: Some("Audio/Source".into()),
            media_name: None,
            process_binary: None,
            target_object: None,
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
                node_nick: None,
                application_name: Some("cs2".into()),
                media_class: Some("Stream/Input/Audio".into()),
                media_name: None,
                process_binary: None,
                target_object: None,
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
            node_nick: None,
            application_name: Some("vesktop".into()),
            media_class: Some("Stream/Output/Audio".into()),
            media_name: None,
            process_binary: None,
            target_object: None,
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
            node_nick: None,
            application_name: Some("OBS".into()),
            media_class: Some("Stream/Input/Audio".into()),
            media_name: None,
            process_binary: None,
            target_object: None,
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
            node_nick: None,
            application_name: Some("OBS".into()),
            media_class: Some("Stream/Input/Audio".into()),
            media_name: None,
            process_binary: None,
            target_object: None,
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
            node_nick: None,
            application_name: Some("java".into()),
            media_class: Some("Stream/Output/Audio".into()),
            media_name: None,
            process_binary: None,
            target_object: None,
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
            node_nick: None,
            application_name: None,
            media_class: Some("Audio/Sink".into()),
            media_name: None,
            process_binary: None,
            target_object: None,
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
            node_nick: None,
            application_name: Some("OBS".into()),
            media_class: Some("Stream/Input/Audio".into()),
            media_name: None,
            process_binary: None,
            target_object: None,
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

    #[test]
    fn per_instance_alias_routes_and_deny_persist_across_restart_for_identical_obs_streams() {
        let mut graph_boot1 = AudioGraph::new();
        let make_obs_rec = |id: u32, port_id: u32| {
            (
                NodeInfo {
                    id,
                    node_name: Some("OBS".into()),
                    node_description: None,
                    node_nick: None,
                    application_name: Some("OBS".into()),
                    media_name: None,
                    process_binary: None,
                    target_object: None,
                    media_class: Some("Stream/Input/Audio".into()),
                    node_latency: None,
                    node_rate: None,
                },
                PortInfo {
                    id: port_id,
                    node_id: id,
                    port_name: Some("input_FL".into()),
                    direction: PortDirection::Input,
                    channel: Some("FL".into()),
                },
            )
        };
        let make_obs_mon = |id: u32, port_id: u32| {
            (
                NodeInfo {
                    id,
                    node_name: Some("OBS-Monitor".into()),
                    node_description: None,
                    node_nick: None,
                    application_name: Some("OBS".into()),
                    media_name: None,
                    process_binary: None,
                    target_object: None,
                    media_class: Some("Stream/Output/Audio".into()),
                    node_latency: None,
                    node_rate: None,
                },
                PortInfo {
                    id: port_id,
                    node_id: id,
                    port_name: Some("output_FL".into()),
                    direction: PortDirection::Output,
                    channel: Some("FL".into()),
                },
            )
        };
        let java_node = NodeInfo {
            id: 80,
            node_name: Some("java".into()),
            node_description: None,
            node_nick: None,
            application_name: Some("java".into()),
            media_name: None,
            process_binary: None,
            target_object: None,
            media_class: Some("Stream/Output/Audio".into()),
            node_latency: None,
            node_rate: None,
        };
        let java_port = PortInfo {
            id: 801,
            node_id: 80,
            port_name: Some("output_FL".into()),
            direction: PortDirection::Output,
            channel: Some("FL".into()),
        };
        let speakers_node = NodeInfo {
            id: 53,
            node_name: Some("alsa_output.pci".into()),
            node_description: None,
            node_nick: None,
            application_name: None,
            media_name: None,
            process_binary: None,
            target_object: None,
            media_class: Some("Audio/Sink".into()),
            node_latency: None,
            node_rate: None,
        };
        let speakers_port = PortInfo {
            id: 531,
            node_id: 53,
            port_name: Some("playback_FL".into()),
            direction: PortDirection::Input,
            channel: Some("FL".into()),
        };

        let (obs_rec_0, obs_rec_0_p) = make_obs_rec(72, 721);
        let (obs_rec_1, obs_rec_1_p) = make_obs_rec(89, 891);
        let (obs_mon_0, obs_mon_0_p) = make_obs_mon(113, 1131);
        let (obs_mon_1, _obs_mon_1_p) = make_obs_mon(121, 1211);

        graph_boot1.upsert_node(java_node.clone());
        graph_boot1.upsert_port(java_port.clone());
        graph_boot1.upsert_node(speakers_node.clone());
        graph_boot1.upsert_port(speakers_port.clone());
        graph_boot1.upsert_node(obs_rec_0.clone());
        graph_boot1.upsert_port(obs_rec_0_p.clone());
        graph_boot1.upsert_node(obs_rec_1.clone());
        graph_boot1.upsert_port(obs_rec_1_p.clone());
        graph_boot1.upsert_node(obs_mon_0.clone());
        graph_boot1.upsert_port(obs_mon_0_p.clone());
        graph_boot1.upsert_node(obs_mon_1.clone());

        // Prejmenovani jen druheho OBS Recording Streamu (#89 -> instance 1) a prvniho Monitoru (#113 -> instance 0)
        let rec_1_matcher = exact_node_matcher_for_identities(
            obs_rec_1.identity(),
            graph_boot1.nodes().map(NodeInfo::identity),
            None,
        )
        .expect("matcher");
        assert_eq!(rec_1_matcher.instance, Some(1));

        let mon_0_matcher = exact_node_matcher_for_identities(
            obs_mon_0.identity(),
            graph_boot1.nodes().map(NodeInfo::identity),
            None,
        )
        .expect("matcher");
        assert_eq!(mon_0_matcher.instance, Some(0));

        let mut cfg = Config {
            alias: vec![
                crate::config::AliasRule {
                    matcher: rec_1_matcher,
                    display_name: "OBS Hra".into(),
                },
                crate::config::AliasRule {
                    matcher: mon_0_matcher,
                    display_name: "OBS Monitor Alerts".into(),
                },
            ],
            ..Default::default()
        };

        // Pripojeni java -> jen druhy OBS (#89), a odpojeni jen prvniho OBS-Monitoru (#113) -> Repro
        assert!(record_manual_connect_in_graph(
            &mut cfg,
            &graph_boot1,
            &java_node,
            &java_port,
            &obs_rec_1,
            &obs_rec_1_p,
        ));
        assert_eq!(
            record_manual_disconnect_in_graph(
                &mut cfg,
                &graph_boot1,
                &obs_mon_0,
                &obs_mon_0_p,
                &speakers_node,
                &speakers_port,
                true,
            ),
            DisconnectPersistResult::SavedDenyRule
        );

        let engine_b1 = RuleEngine::new(cfg.clone());
        assert_eq!(
            engine_b1.resolve_alias_in_graph(&obs_rec_0, &graph_boot1),
            None
        );
        assert_eq!(
            engine_b1
                .resolve_alias_in_graph(&obs_rec_1, &graph_boot1)
                .as_deref(),
            Some("OBS Hra")
        );
        assert_eq!(
            engine_b1
                .resolve_alias_in_graph(&obs_mon_0, &graph_boot1)
                .as_deref(),
            Some("OBS Monitor Alerts")
        );
        assert_eq!(
            engine_b1.resolve_alias_in_graph(&obs_mon_1, &graph_boot1),
            None
        );

        // Simulace restartu PC/OBS: vsechna PipeWire ID jsou uplne jina!
        let mut graph_boot2 = AudioGraph::new();
        let java_b2 = NodeInfo {
            id: 300,
            ..java_node
        };
        let java_p_b2 = PortInfo {
            id: 3001,
            node_id: 300,
            ..java_port
        };
        let spk_b2 = NodeInfo {
            id: 210,
            ..speakers_node
        };
        let spk_p_b2 = PortInfo {
            id: 2101,
            node_id: 210,
            ..speakers_port
        };
        let (obs_r0_b2, _obs_r0_p_b2) = make_obs_rec(401, 4011);
        let (obs_r1_b2, obs_r1_p_b2) = make_obs_rec(455, 4551);
        let (obs_m0_b2, obs_m0_p_b2) = make_obs_mon(510, 5101);
        let (obs_m1_b2, obs_m1_p_b2) = make_obs_mon(590, 5901);

        graph_boot2.upsert_node(java_b2);
        graph_boot2.upsert_port(java_p_b2.clone());
        graph_boot2.upsert_node(spk_b2.clone());
        graph_boot2.upsert_port(spk_p_b2.clone());
        graph_boot2.upsert_node(obs_r0_b2.clone());
        graph_boot2.upsert_port(_obs_r0_p_b2);
        graph_boot2.upsert_node(obs_r1_b2.clone());
        graph_boot2.upsert_port(obs_r1_p_b2.clone());
        graph_boot2.upsert_node(obs_m0_b2.clone());
        graph_boot2.upsert_port(obs_m0_p_b2.clone());
        graph_boot2.upsert_node(obs_m1_b2.clone());
        graph_boot2.upsert_port(obs_m1_p_b2.clone());

        let tmp = std::env::temp_dir().join(format!("crimp-inst-{}.toml", std::process::id()));
        crate::config::save_config(&tmp, &cfg).expect("save_config");
        let reloaded = crate::config::load_existing(&tmp).expect("load_existing");
        let _ = std::fs::remove_file(&tmp);

        let engine_b2 = RuleEngine::new(reloaded);
        assert_eq!(
            engine_b2.resolve_alias_in_graph(&obs_r0_b2, &graph_boot2),
            None
        );
        assert_eq!(
            engine_b2
                .resolve_alias_in_graph(&obs_r1_b2, &graph_boot2)
                .as_deref(),
            Some("OBS Hra")
        );
        assert_eq!(
            engine_b2
                .resolve_alias_in_graph(&obs_m0_b2, &graph_boot2)
                .as_deref(),
            Some("OBS Monitor Alerts")
        );
        assert_eq!(
            engine_b2.resolve_alias_in_graph(&obs_m1_b2, &graph_boot2),
            None
        );

        // Route po restartu miri PRESNE na druhy OBS (#455), ne na prvni (#401)!
        let actions = engine_b2.plan_routes(&graph_boot2);
        assert_eq!(actions.len(), 1);
        assert!(matches!(
            &actions[0],
            RouteAction::CreateLink {
                output_node_id: 300,
                input_node_id: 455,
                ..
            }
        ));

        // Deny po restartu blokuje JEN prvni OBS-Monitor (#510 -> #210), druhy (#590 -> #210) zustava povolen!
        assert!(
            engine_b2
                .find_deny_for_endpoints_in_graph(
                    &graph_boot2,
                    Some(&obs_m0_b2),
                    Some(&obs_m0_p_b2),
                    Some(&spk_b2),
                    Some(&spk_p_b2),
                )
                .is_some()
        );
        assert!(
            engine_b2
                .find_deny_for_endpoints_in_graph(
                    &graph_boot2,
                    Some(&obs_m1_b2),
                    Some(&obs_m1_p_b2),
                    Some(&spk_b2),
                    Some(&spk_p_b2),
                )
                .is_none()
        );
    }

    #[test]
    fn exact_matcher_omits_instance_when_metadata_is_unique() {
        let mc_game = NodeInfo {
            id: 10,
            node_name: Some("java".into()),
            node_description: None,
            node_nick: None,
            application_name: Some("java".into()),
            media_name: Some("OpenAL Soft".into()),
            process_binary: Some("java".into()),
            target_object: None,
            media_class: Some("Stream/Output/Audio".into()),
            node_latency: None,
            node_rate: None,
        };
        let voice_chat = NodeInfo {
            id: 11,
            media_name: Some("Simple Voice Chat".into()),
            ..mc_game.clone()
        };
        let dup_a = NodeInfo {
            id: 20,
            node_name: Some("OBS".into()),
            node_description: None,
            node_nick: None,
            application_name: Some("OBS".into()),
            media_name: None,
            process_binary: Some("obs".into()),
            target_object: None,
            media_class: Some("Stream/Input/Audio".into()),
            node_latency: None,
            node_rate: None,
        };
        let dup_b = NodeInfo {
            id: 21,
            ..dup_a.clone()
        };
        let nodes = [&mc_game, &voice_chat, &dup_a, &dup_b];

        let m_game = exact_node_matcher_for_identities(
            mc_game.identity(),
            nodes.iter().map(|n| n.identity()),
            Some("output_FL"),
        )
        .expect("matcher");
        assert_eq!(m_game.instance, None);
        assert_eq!(m_game.media_name.as_deref(), Some("OpenAL Soft"));
        assert_eq!(m_game.process_binary.as_deref(), Some("java"));

        let m_dup_b = exact_node_matcher_for_identities(
            dup_b.identity(),
            nodes.iter().map(|n| n.identity()),
            Some("input_FL"),
        )
        .expect("matcher");
        assert_eq!(m_dup_b.instance, Some(1));
    }

    #[test]
    fn manual_connect_removes_disabled_opposing_deny_and_deduplicates_routes() {
        let out_node = NodeInfo {
            id: 1,
            node_name: Some("java".into()),
            node_description: None,
            node_nick: None,
            application_name: Some("java".into()),
            media_name: Some("Game Audio".into()),
            process_binary: Some("java".into()),
            target_object: None,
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
            node_name: Some("crimp_stream_game".into()),
            node_description: None,
            node_nick: None,
            application_name: None,
            media_name: None,
            process_binary: None,
            target_object: None,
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
        let mut graph = AudioGraph::new();
        graph.upsert_node(out_node.clone());
        graph.upsert_port(out_port.clone());
        graph.upsert_node(in_node.clone());
        graph.upsert_port(in_port.clone());

        let src_m = endpoint_matcher_in_graph(&graph, &out_node, &out_port).expect("src");
        let dst_m = endpoint_matcher_in_graph(&graph, &in_node, &in_port).expect("dst");
        let mut cfg = Config {
            deny: vec![DenyRule {
                name: "Odpojeno: old".into(),
                enabled: false,
                source: src_m.clone(),
                target: dst_m.clone(),
            }],
            route: vec![
                RouteRule {
                    name: "Spojeno: dup1".into(),
                    enabled: false,
                    exclusive: true,
                    source: src_m.clone(),
                    target: dst_m.clone(),
                },
                RouteRule {
                    name: "Spojeno: dup2".into(),
                    enabled: true,
                    exclusive: false,
                    source: src_m,
                    target: dst_m,
                },
            ],
            ..Default::default()
        };

        assert!(record_manual_connect_in_graph(
            &mut cfg, &graph, &out_node, &out_port, &in_node, &in_port
        ));
        assert!(cfg.deny.is_empty());
        assert_eq!(cfg.route.len(), 1);
        assert!(cfg.route[0].enabled);
        assert!(!cfg.route[0].exclusive);
    }

    #[test]
    fn cleanup_rules_and_diagnostics_detect_duplicates_stale_hw_and_ambiguity() {
        let m_live = NodeMatcher {
            node_name: Some("alsa_output.usb-Headset.analog-stereo".into()),
            media_class: Some("Audio/Sink".into()),
            ..Default::default()
        };
        let m_dead = NodeMatcher {
            node_name: Some("alsa_output.pci-0000_0c_00.6.analog-stereo".into()),
            media_class: Some("Audio/Sink".into()),
            ..Default::default()
        };
        let m_stream_no_inst = NodeMatcher {
            node_name: Some("java".into()),
            media_class: Some("Stream/Output/Audio".into()),
            ..Default::default()
        };
        let m_stream_inst = NodeMatcher {
            node_name: Some("OBS".into()),
            media_class: Some("Stream/Input/Audio".into()),
            instance: Some(4),
            ..Default::default()
        };

        assert!(is_asymmetric_instance_rule(&m_stream_no_inst, &m_stream_inst));
        assert!(!is_asymmetric_instance_rule(&m_stream_no_inst, &m_live));

        let mut cfg = Config {
            route: vec![
                RouteRule {
                    name: "Spojeno: off".into(),
                    enabled: false,
                    exclusive: false,
                    source: m_stream_no_inst.clone(),
                    target: m_live.clone(),
                },
                RouteRule {
                    name: "Dead HW".into(),
                    enabled: true,
                    exclusive: false,
                    source: m_stream_no_inst.clone(),
                    target: m_dead.clone(),
                },
                RouteRule {
                    name: "Keep".into(),
                    enabled: true,
                    exclusive: false,
                    source: m_stream_no_inst.clone(),
                    target: m_live.clone(),
                },
                RouteRule {
                    name: "Dup".into(),
                    enabled: true,
                    exclusive: false,
                    source: m_stream_no_inst.clone(),
                    target: m_live.clone(),
                },
            ],
            deny: vec![
                DenyRule {
                    name: "Odpojeno: off".into(),
                    enabled: false,
                    source: m_stream_no_inst.clone(),
                    target: m_live.clone(),
                },
                DenyRule {
                    name: "Dead deny".into(),
                    enabled: true,
                    source: m_dead,
                    target: m_stream_no_inst.clone(),
                },
            ],
            ..Default::default()
        };

        let mut live = HashSet::new();
        live.insert("alsa_output.usb-Headset.analog-stereo".to_string());
        let summary = cleanup_rules_with_nodes(&mut cfg, Some(&live));
        assert_eq!(summary.removed_disabled_auto_rules, 2);
        assert_eq!(summary.removed_stale_hardware_rules, 2);
        assert_eq!(summary.removed_duplicate_routes, 1);
        assert_eq!(summary.total_removed(), 5);
        assert_eq!(cfg.route.len(), 1);
        assert_eq!(cfg.route[0].name, "Keep");
        assert!(cfg.deny.is_empty());

        let make_snap = |id: u32, name: &str, media_name: Option<&str>| {
            crate::graph::NodeSnapshot {
                id,
                label: name.into(),
                node_name: Some(name.into()),
                node_description: None,
                node_nick: None,
                application_name: Some(name.into()),
                media_name: media_name.map(str::to_string),
                process_binary: None,
                target_object: None,
                media_class: Some("Stream/Input/Audio".into()),
                node_latency: None,
                node_rate: None,
                is_virtual_crimp: false,
                has_custom_alias: false,
                output_ports: vec![],
                input_ports: vec![],
            }
        };
        let snap = GraphSnapshot {
            nodes: vec![
                make_snap(1, "OBS", None),
                make_snap(2, "OBS", None),
                make_snap(3, "java", Some("OpenAL Soft")),
                make_snap(4, "java", Some("Simple Voice Chat")),
            ],
            links: vec![],
        };
        let amb = detect_ambiguous_stream_groups(&snap);
        assert_eq!(amb.len(), 1);
        assert_eq!(amb[0].label, "OBS");
        assert_eq!(amb[0].count, 2);
    }
}
