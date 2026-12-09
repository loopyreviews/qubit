//! Permissions (k9s `:rbac` / `:policy`): for a ServiceAccount, User or Group, every rule it holds
//! through (Cluster)RoleBindings and the groups it belongs to; for a Role or ClusterRole, who is
//! bound to it; and a can-i check (SubjectAccessReview / SelfSubjectAccessReview on live clusters).

use crate::ssh::widgets;
use crate::views::kb::{PermMode, PermTarget, kind_word};
use crate::workspace::Workspace;
use gpui::{relative, AnyElement, Context, Focusable, FontWeight, Window, div, prelude::*};
use qubit_kube::ResourceKind;
use qubit_kube::rbac::{self, EffectiveRule, Subject, SubjectKind};
use qubit_ui::{
    FONT_MONO, QubitTheme, Transition, alpha, qubit_glyph, qubit_icon, spx as px, tween_from,
};
use serde_json::Value;

const LIST_W: f32 = 290.0;

fn subject_icon(k: SubjectKind) -> &'static str {
    match k {
        SubjectKind::ServiceAccount => ResourceKind::ServiceAccounts.icon(),
        SubjectKind::User => "user",
        SubjectKind::Group => "users",
    }
}

fn subject_badge(k: SubjectKind, t: &QubitTheme) -> gpui::Div {
    let label = match k {
        SubjectKind::ServiceAccount => "SERVICE ACCOUNT",
        SubjectKind::User => "USER",
        SubjectKind::Group => "GROUP",
    };
    widgets::badge(label, widgets::neutral(t), gpui::white(), None)
}

/// Rules of a Role/ClusterRole object, one line each: `(resources, verbs)`.
fn role_rules(raw: &Value) -> Vec<(String, String)> {
    let list = |r: &Value, k: &str| -> Vec<String> {
        r.get(k)
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|s| s.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    };
    raw.get("rules")
        .and_then(|v| v.as_array())
        .map(|rules| {
            rules
                .iter()
                .map(|r| {
                    let urls = list(r, "nonResourceURLs");
                    let res = if !urls.is_empty() {
                        urls.join(", ")
                    } else {
                        let groups = list(r, "apiGroups");
                        let names = list(r, "resourceNames");
                        let mut out: Vec<String> = Vec::new();
                        for res in list(r, "resources") {
                            for g in if groups.is_empty() {
                                vec![String::new()]
                            } else {
                                groups.clone()
                            } {
                                out.push(if g.is_empty() {
                                    res.clone()
                                } else {
                                    format!("{res}.{g}")
                                });
                            }
                        }
                        let mut s = out.join(", ");
                        if !names.is_empty() {
                            s.push_str(&format!(" [{}]", names.join(", ")));
                        }
                        s
                    };
                    (res, list(r, "verbs").join(", "))
                })
                .collect()
        })
        .unwrap_or_default()
}

impl Workspace {
    /// What the view shows when nothing was picked yet: the first non-system subject with rules.
    pub(crate) fn perm_default(&self) -> Option<PermTarget> {
        match self.kb.perm_mode {
            PermMode::Subjects => {
                let subjects = rbac::known_subjects(&self.snapshot);
                let ns = self.selected_namespace.as_deref();
                subjects
                    .iter()
                    .filter(|s| ns.is_none_or(|n| s.namespace.as_deref() == Some(n)))
                    .find(|s| {
                        !s.name.starts_with("system:")
                            && s.namespace.as_deref() != Some("kube-system")
                            && !rbac::effective_rules(&self.snapshot, s).is_empty()
                    })
                    .or_else(|| subjects.first())
                    .cloned()
                    .map(PermTarget::Subject)
            }
            PermMode::Roles => self
                .snapshot
                .rows(ResourceKind::ClusterRoles)
                .iter()
                .find(|r| !r.name.starts_with("system:"))
                .map(|r| PermTarget::Role("ClusterRole".into(), r.name.clone(), None)),
        }
    }

    pub(crate) fn render_permissions(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = QubitTheme::of(cx);
        let target = self.kb.perm.clone().or_else(|| self.perm_default());
        let enter_p = tween_from(
            ("perm-in", self.mode_gen),
            0.0,
            1.0,
            Transition::PANEL,
            window,
        );
        let header = widgets::page_header(
            "Permissions",
            None,
            enter_p,
            [
                self.kb_ns_chip(cx),
                Some(self.kb_segmented(
                    "perm-mode",
                    &[(PermMode::Subjects, "Subjects"), (PermMode::Roles, "Roles")],
                    self.kb.perm_mode,
                    |this, m, _| {
                        if this.kb.perm_mode != m {
                            this.kb.perm_mode = m;
                            this.kb.perm = None;
                            this.kb.cani = None;
                        }
                    },
                    cx,
                )),
                Some(self.kb_search_field(220.0, cx)),
            ]
            .into_iter()
            .flatten()
            .collect(),
            &t,
        );

        // Roles and bindings come with the second stage of a cluster load.
        if !self.snapshot.resources.contains_key(&ResourceKind::ClusterRoleBindings) && (self.loading || self.fetching) {
            let c = qubit_ui::bone_color(&t);
            let body = qubit_ui::skeleton(window, cx)
                .flex()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .w(px(LIST_W))
                        .flex_shrink_0()
                        .h_full()
                        .border_r_1()
                        .border_color(t.rule)
                        .child(qubit_ui::skeleton_list(12, qubit_ui::SkelRow { height: 44.0, lead: Some((15.0, false)), sub: true, trailing: &[] }, c)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .p(px(18.0))
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .child(qubit_ui::bone(180.0, 14.0, c))
                        .child(qubit_ui::bone(260.0, 8.0, c))
                        .child(div().h(px(8.0)))
                        .child(qubit_ui::skeleton_list(7, qubit_ui::SkelRow { height: 40.0, lead: None, sub: false, trailing: &[64.0, 64.0] }, c).mx(px(-16.0))),
                );
            return widgets::list_page(header, body, &t);
        }

        let body = div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("perm-list")
                    .w(px(LIST_W))
                    .flex_shrink_0()
                    .h_full()
                    .overflow_y_scroll()
                    .border_r_1()
                    .border_color(t.rule)
                    .py(px(6.0))
                    .children(self.render_perm_list(target.as_ref(), cx)),
            )
            .child(
                div()
                    .id("perm-detail")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .child(match &target {
                        Some(PermTarget::Role(kind, name, ns)) => {
                            self.render_role_detail(kind, name, ns.as_deref(), cx)
                        }
                        Some(PermTarget::Subject(s)) => {
                            self.render_subject_detail(Some(s), window, cx)
                        }
                        Some(PermTarget::You) => self.render_subject_detail(None, window, cx),
                        None => widgets::empty_state("key", "No RBAC objects", None, None, &t)
                            .into_any_element(),
                    }),
            );
        widgets::list_page(header, body, &t)
    }

    #[allow(clippy::too_many_arguments)]
    fn perm_list_row(
        &self,
        id: impl Into<gpui::ElementId>,
        icon: &'static str,
        title: String,
        sub: Option<String>,
        selected: bool,
        target: PermTarget,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = QubitTheme::of(cx);
        widgets::list_row(id, &t)
            .h(px(32.0))
            .gap(px(8.0))
            .cursor_pointer()
            .when(selected, |d| d.bg(t.pane))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.kb.perm = Some(target.clone());
                this.kb.cani = None;
                cx.notify();
            }))
            .child(qubit_glyph(
                icon,
                13.5,
                if selected { t.ink } else { t.muted },
            ))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.5))
                    .font_weight(if selected {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(t.ink)
                    .child(title),
            )
            .when_some(sub, |d, s| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .text_color(t.muted)
                        .child(s),
                )
            })
            .into_any_element()
    }

    fn render_perm_list(
        &self,
        target: Option<&PermTarget>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t = QubitTheme::of(cx);
        let q = self.filter_query.trim().to_ascii_lowercase();
        let ns = self.selected_namespace.as_deref();
        let mut out = Vec::new();
        let group_title = |label: &str, n: usize| {
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(16.0))
                .pt(px(10.0))
                .pb(px(3.0))
                .child(widgets::section_title(label.to_string(), &t))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(t.muted)
                        .child(n.to_string()),
                )
                .into_any_element()
        };
        match self.kb.perm_mode {
            PermMode::Subjects => {
                if q.is_empty() || "you".contains(&q) {
                    out.push(self.perm_list_row(
                        "perm-you",
                        "user",
                        "You".into(),
                        Some(self.primary_context_name()),
                        target == Some(&PermTarget::You),
                        PermTarget::You,
                        cx,
                    ));
                }
                let subjects: Vec<Subject> = rbac::known_subjects(&self.snapshot)
                    .into_iter()
                    .filter(|s| {
                        ns.is_none_or(|n| {
                            s.kind != SubjectKind::ServiceAccount
                                || s.namespace.as_deref() == Some(n)
                        })
                    })
                    .filter(|s| q.is_empty() || s.display().to_ascii_lowercase().contains(&q))
                    .collect();
                for (kind, label) in [
                    (SubjectKind::ServiceAccount, "Service Accounts"),
                    (SubjectKind::User, "Users"),
                    (SubjectKind::Group, "Groups"),
                ] {
                    let list: Vec<&Subject> = subjects.iter().filter(|s| s.kind == kind).collect();
                    if list.is_empty() {
                        continue;
                    }
                    out.push(group_title(label, list.len()));
                    for (i, s) in list.into_iter().enumerate() {
                        let target_s = PermTarget::Subject(s.clone());
                        let selected = target == Some(&target_s);
                        let (title, sub) = match (&s.namespace, ns) {
                            (Some(n), None) => (s.name.clone(), Some(n.clone())),
                            _ => (s.name.clone(), None),
                        };
                        out.push(self.perm_list_row(
                            gpui::ElementId::Name(format!("perm-s-{}-{i}", kind.label()).into()),
                            subject_icon(kind),
                            title,
                            sub,
                            selected,
                            target_s,
                            cx,
                        ));
                    }
                }
            }
            PermMode::Roles => {
                for (kind, label, word) in [
                    (ResourceKind::ClusterRoles, "Cluster Roles", "ClusterRole"),
                    (ResourceKind::Roles, "Roles", "Role"),
                ] {
                    let rows: Vec<_> = self
                        .snapshot
                        .rows(kind)
                        .iter()
                        .filter(|r| {
                            kind == ResourceKind::ClusterRoles
                                || ns.is_none_or(|n| r.namespace.as_deref() == Some(n))
                        })
                        .filter(|r| q.is_empty() || r.name.to_ascii_lowercase().contains(&q))
                        .collect();
                    if rows.is_empty() {
                        continue;
                    }
                    out.push(group_title(label, rows.len()));
                    for (i, r) in rows.into_iter().enumerate() {
                        let tgt =
                            PermTarget::Role(word.into(), r.name.clone(), r.namespace.clone());
                        let selected = target == Some(&tgt);
                        out.push(self.perm_list_row(
                            gpui::ElementId::Name(format!("perm-r-{word}-{i}").into()),
                            kind.icon(),
                            r.name.clone(),
                            if ns.is_none() {
                                r.namespace.clone()
                            } else {
                                None
                            },
                            selected,
                            tgt,
                            cx,
                        ));
                    }
                }
            }
        }
        if out.is_empty() {
            out.push(
                widgets::empty_state("search", "No matches", None, None, &t).into_any_element(),
            );
        }
        out
    }

    fn detail_title(
        &self,
        icon: &'static str,
        title: String,
        ns: Option<String>,
        badge: gpui::Div,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = QubitTheme::of(cx);
        div()
            .flex()
            .items_center()
            .gap(px(9.0))
            .child(qubit_glyph(icon, 17.0, t.ink_soft))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(17.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.ink)
                    .child(title),
            )
            .when_some(ns, |d, n| d.child(widgets::chip(n, &t)))
            .child(badge)
            .into_any_element()
    }

    fn render_subject_detail(
        &self,
        subject: Option<&Subject>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = QubitTheme::of(cx);
        let title = match subject {
            Some(s) => self.detail_title(
                subject_icon(s.kind),
                s.name.clone(),
                s.namespace.clone(),
                subject_badge(s.kind, &t),
                cx,
            ),
            None => self.detail_title(
                "user",
                "You".into(),
                Some(self.primary_context_name()),
                widgets::badge("CURRENT USER", widgets::neutral(&t), gpui::white(), None),
                cx,
            ),
        };
        let rules = subject.map(|s| rbac::effective_rules(&self.snapshot, s));
        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .p(px(18.0))
            .child(title)
            .child(self.render_can_i_box(window, cx))
            .when_some(rules, |d, rules| d.child(self.render_rules_table(&rules, cx)))
            .when(subject.is_none(), |d| {
                d.child(
                    div()
                        .px(px(2.0))
                        .text_size(px(12.0))
                        .text_color(t.muted)
                        .child("Checks run with your kubeconfig credentials, so the API server answers. Pick a subject to see its rules."),
                )
            })
            .into_any_element()
    }

    fn render_can_i_box(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let focused = self
            .kb
            .cani_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        let result: Option<AnyElement> = self.kb.cani.as_ref().map(|c| {
            let server = c.server.as_ref().and_then(|r| r.as_ref().ok());
            let allowed = server.map(|(a, _)| *a).unwrap_or(c.local.is_some());
            let why = match (&c.local, server) {
                (Some((b, r)), _) => format!("via {b} → {r}"),
                (None, Some((_, reason))) if !reason.is_empty() => reason.clone(),
                _ if allowed => String::new(),
                _ => "No rule allows it".into(),
            };
            let pending = c.checking && c.server.is_none();
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(if pending && c.local.is_none() {
                            widgets::badge("CHECKING", widgets::neutral(&t), gpui::white(), None)
                        } else if allowed {
                            widgets::badge(
                                "ALLOWED",
                                widgets::green(),
                                gpui::white(),
                                Some("check"),
                            )
                        } else {
                            widgets::badge("DENIED", widgets::red(), gpui::white(), Some("x"))
                        })
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(11.5))
                                .text_color(t.ink_soft)
                                .child(format!(
                                    "{} {}{}{}",
                                    c.query.verb,
                                    if c.query.group.is_empty() {
                                        c.query.resource.clone()
                                    } else {
                                        format!("{}.{}", c.query.resource, c.query.group)
                                    },
                                    c.query
                                        .name
                                        .as_deref()
                                        .map(|n| format!("/{n}"))
                                        .unwrap_or_default(),
                                    c.query
                                        .namespace
                                        .as_deref()
                                        .map(|n| format!(" -n {n}"))
                                        .unwrap_or_default()
                                )),
                        )
                        .when(!why.is_empty(), |d| {
                            d.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.0))
                                    .text_color(t.muted)
                                    .child(why),
                            )
                        }),
                )
                .when_some(c.server.as_ref().and_then(|r| r.as_ref().err()), |d, e| {
                    d.child(widgets::error_line(format!("Server check failed: {e}")))
                })
                .into_any_element()
        });
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(12.0))
            .rounded(px(10.0))
            .bg(t.pane)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.ink)
                            .child("Can I"),
                    )
                    .child(div().flex_1().min_w_0().child(widgets::field(
                        &self.kb.cani_input,
                        Some("shield-check"),
                        None,
                        focused,
                        &t,
                    )))
                    .child(
                        self.kb_primary_button("cani-check-btn", "Check", cx)
                            .on_click(cx.listener(|this, _, _, cx| this.kb_run_can_i(cx))),
                    ),
            )
            .children(result)
            .into_any_element()
    }

    fn render_rules_table(&self, rules: &[EffectiveRule], cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let header = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .h(px(32.0))
            .px(px(12.0))
            .rounded(px(999.0))
            .bg(t.pane)
            .text_size(px(11.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(t.muted)
            .child(div().flex_1().child("RESOURCE"))
            .children([("VERBS", 170.0), ("SCOPE", 110.0), ("VIA", 250.0)].map(|(label, w)| {
                div()
                    .relative()
                    .w(col_width(cx, EFFECTIVE, label, w))
                    .flex_shrink_0()
                    .child(label)
                    .child(crate::columns::grip(EFFECTIVE, label, crate::columns::Edge::Left, &t, cx))
            }));
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(widgets::section_title("Rules", &t))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(t.muted)
                            .child(rules.len().to_string()),
                    ),
            )
            .child(if rules.is_empty() {
                div()
                    .py(px(10.0))
                    .text_size(px(12.5))
                    .text_color(t.muted)
                    .child("No bindings")
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(header)
                    .children(
                        rules
                            .iter()
                            .enumerate()
                            .map(|(i, r)| self.render_rule_row(i, r, cx)),
                    )
                    .into_any_element()
            })
            .into_any_element()
    }

    fn render_rule_row(&self, i: usize, r: &EffectiveRule, cx: &mut Context<Self>) -> AnyElement {
        let t = QubitTheme::of(cx);
        let binding_uid = self
            .snapshot
            .rows(r.binding_kind)
            .iter()
            .find(|b| b.name == r.binding_name && b.namespace == r.binding_namespace)
            .map(|b| b.uid.clone());
        let bkind = r.binding_kind;
        let via = format!("{} → {} {}", r.binding_name, r.role_kind, r.role_name);
        div()
            .id(("perm-rule", i))
            .flex()
            .items_center()
            .gap(px(10.0))
            .min_h(px(32.0))
            .px(px(12.0))
            .rounded(px(9.0))
            .hover(|s| s.bg(t.hover))
            .when(binding_uid.is_some(), |d| d.cursor_pointer())
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(uid) = &binding_uid {
                    this.kb_inspect(bkind, uid, window, cx);
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when(r.is_wildcard(), |d| {
                        d.child(widgets::badge(
                            "ALL",
                            widgets::yellow(),
                            qubit_ui::hex(0x111111),
                            None,
                        ))
                    })
                    .when(r.role_missing, |d| {
                        d.child(widgets::badge(
                            "ROLE MISSING",
                            widgets::red(),
                            gpui::white(),
                            None,
                        ))
                    })
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family(FONT_MONO)
                            .text_size(px(11.5))
                            .text_color(t.ink)
                            .child(if r.role_missing {
                                "—".to_string()
                            } else {
                                r.resource_label()
                            }),
                    ),
            )
            .child(
                div()
                    .w(col_width(cx, EFFECTIVE, "VERBS", 170.0)).flex_shrink_0()
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(t.ink_soft)
                    .child(r.verbs.join(", ")),
            )
            .child(
                div()
                    .w(col_width(cx, EFFECTIVE, "SCOPE", 110.0)).flex_shrink_0()
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(t.muted)
                    .child(r.scope.clone().unwrap_or_else(|| "Cluster".into())),
            )
            .child(
                div()
                    .w(col_width(cx, EFFECTIVE, "VIA", 250.0)).flex_shrink_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(t.ink_soft)
                            .child(via),
                    )
                    .when_some(r.via_group.clone(), |d, g| {
                        d.child(
                            div()
                                .truncate()
                                .text_size(px(11.0))
                                .text_color(alpha(t.muted, 0.9))
                                .child(format!("{} · group {g}", kind_word(r.binding_kind))),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_role_detail(
        &self,
        kind: &str,
        name: &str,
        ns: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = QubitTheme::of(cx);
        let rk = if kind == "ClusterRole" {
            ResourceKind::ClusterRoles
        } else {
            ResourceKind::Roles
        };
        let role = self.snapshot.rows(rk).iter().find(|r| {
            r.name == name && (rk == ResourceKind::ClusterRoles || r.namespace.as_deref() == ns)
        });
        let bindings = rbac::bound_to(&self.snapshot, kind, name, ns);
        let subjects: Vec<(Subject, String, Option<String>)> = bindings
            .iter()
            .flat_map(|b| {
                let via = format!("{} {}", kind_word(b.binding_kind), b.binding_name);
                let scope = if b.binding_kind == ResourceKind::RoleBindings {
                    b.namespace.clone()
                } else {
                    None
                };
                b.subjects
                    .iter()
                    .map(move |s| (s.clone(), via.clone(), scope.clone()))
            })
            .collect();
        let rules = role.map(|r| role_rules(&r.raw_json)).unwrap_or_default();
        let badge = widgets::badge(
            if kind == "ClusterRole" {
                "CLUSTER ROLE"
            } else {
                "ROLE"
            },
            widgets::neutral(&t),
            gpui::white(),
            None,
        );
        let col_header = |cx: &gpui::App, table: &'static str, cols: &[(&'static str, Option<f32>)]| {
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .h(px(32.0))
                .px(px(12.0))
                .rounded(px(999.0))
                .bg(t.pane)
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.muted)
                .children(cols.iter().map(|(label, w)| match w {
                    Some(w) => div()
                        .relative()
                        .w(col_width(cx, table, label, *w))
                        .flex_shrink_0()
                        .child(*label)
                        .child(crate::columns::grip(table, label, crate::columns::Edge::Left, &t, cx)),
                    None => div().flex_1().child(*label),
                }))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .p(px(18.0))
            .child(self.detail_title(rk.icon(), name.to_string(), ns.map(String::from), badge, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(widgets::section_title("Bound to", &t))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(t.muted)
                                    .child(subjects.len().to_string()),
                            ),
                    )
                    .child(if subjects.is_empty() {
                        div()
                            .py(px(10.0))
                            .text_size(px(12.5))
                            .text_color(t.muted)
                            .child("Nobody")
                            .into_any_element()
                    } else {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(col_header(cx, BOUND, &[
                                ("SUBJECT", None),
                                ("SCOPE", Some(110.0)),
                                ("VIA", Some(250.0)),
                            ]))
                            .children(subjects.into_iter().enumerate().map(
                                |(i, (s, via, scope))| {
                                    let target = PermTarget::Subject(s.clone());
                                    div()
                                        .id(("perm-bound", i))
                                        .flex()
                                        .items_center()
                                        .gap(px(10.0))
                                        .h(px(32.0))
                                        .px(px(12.0))
                                        .rounded(px(9.0))
                                        .cursor_pointer()
                                        .hover(|st| st.bg(t.hover))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.kb.perm_mode = PermMode::Subjects;
                                            this.kb.perm = Some(target.clone());
                                            this.kb.cani = None;
                                            cx.notify();
                                        }))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .child(qubit_glyph(
                                                    subject_icon(s.kind),
                                                    13.5,
                                                    t.muted,
                                                ))
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_size(px(12.5))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(t.ink)
                                                        .child(s.display()),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(11.5))
                                                        .text_color(t.muted)
                                                        .child(s.kind.label()),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .w(col_width(cx, BOUND, "SCOPE", 110.0)).flex_shrink_0()
                                                .text_size(px(12.0))
                                                .text_color(t.muted)
                                                .child(scope.unwrap_or_else(|| "Cluster".into())),
                                        )
                                        .child(
                                            div()
                                                .w(col_width(cx, BOUND, "VIA", 250.0)).flex_shrink_0()
                                                .truncate()
                                                .text_size(px(12.0))
                                                .text_color(t.ink_soft)
                                                .child(via),
                                        )
                                },
                            ))
                            .into_any_element()
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(widgets::section_title("Rules", &t))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(t.muted)
                                    .child(rules.len().to_string()),
                            ),
                    )
                    .child(if role.is_none() {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .py(px(8.0))
                            .child(qubit_icon("alert-triangle", 13.0, t.err))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(t.err)
                                    .child(format!("{kind} {name} doesn't exist")),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(col_header(cx, RULES, &[("RESOURCE", None), ("VERBS", Some(250.0))]))
                            .children(rules.into_iter().map(|(res, verbs)| {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .min_h(px(30.0))
                                    .px(px(12.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .font_family(FONT_MONO)
                                            .text_size(px(11.5))
                                            .text_color(t.ink)
                                            .child(res),
                                    )
                                    .child(
                                        div()
                                            .w(col_width(cx, RULES, "VERBS", 250.0)).flex_shrink_0()
                                            .truncate()
                                            .text_size(px(12.0))
                                            .text_color(t.ink_soft)
                                            .child(verbs),
                                    )
                            }))
                            .into_any_element()
                    }),
            )
            .into_any_element()
    }
}

const BOUND: &str = "permissions-bound";
const EFFECTIVE: &str = "permissions-effective";
const RULES: &str = "permissions-rules";

/// A column's width: where someone dragged it, else its share of the table.
fn col_width(cx: &gpui::App, table: &str, col: &str, default: f32) -> gpui::DefiniteLength {
    match crate::columns::width(cx, table, col) {
        Some(w) => px(w).into(),
        None => col_w(default),
    }
}

/// A rule table column's width, as a share of the table, so the flexible first column keeps room
/// in a narrow pane (fixed widths left "configmaps" a single letter at 1200pt).
fn col_w(w: f32) -> gpui::DefiniteLength {
    relative(match w as i32 {
        110 => 0.16,
        170 => 0.26,
        _ => 0.34,
    })
}
