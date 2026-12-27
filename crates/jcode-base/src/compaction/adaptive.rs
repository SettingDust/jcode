//! Budgeted projection. Source messages are immutable; only the inference copy
//! can contain reduced receipts. Publishing an index is separate from preparing it.
use super::*;
use crate::config::CompactionConfig;

#[derive(Default)]
pub(in super::super) struct Receipts {
    published: Vec<String>,
    pub(in super::super) queue: Vec<String>,
}

fn capacity(window: usize) -> usize {
    // Leave bounded room for the next generation and estimate drift.
    window.saturating_sub((window / 12).min(22000))
}
fn history_budget(
    manager: &CompactionManager,
    cfg: &CompactionConfig,
    window: usize,
    tail: usize,
) -> usize {
    let target = (capacity(window) as f32 * cfg.target_ratio) as usize;
    manager
        .calibrated_char_budget(target.saturating_sub(SYSTEM_OVERHEAD_TOKENS.min(window / 4)))
        .saturating_sub(tail)
}
impl Index {
    fn project(&mut self, cfg: &CompactionConfig, limit: usize, refresh: bool) -> String {
        let policy = &cfg.adaptive;
        let budget =
            limit.saturating_sub(self.snapshot.chars().count() + self.legacy.chars().count() + 24);
        let (mut frozen, mut delta, anchors) =
            self.tree
                .adaptive(budget, false, policy.decay, policy.archive);
        let available = budget.saturating_sub(anchors.chars().count());
        let size = |s: &str| s.chars().count();
        let freeze = refresh
            || !policy.cache_aware
            || size(&frozen) > available
            || size(&delta) > available / 2
            || frozen.is_empty();
        if freeze || available != budget {
            (frozen, delta, _) =
                self.tree
                    .adaptive(available, freeze, policy.decay, policy.archive);
        }
        let mut parts = Vec::new();
        for (name, items) in [
            ("M0", [self.legacy.as_str(), &frozen]),
            ("M1", [&delta[..], ""]),
            ("W0", [&self.snapshot[..], &anchors]),
        ] {
            let text = items
                .into_iter()
                .filter(|v| !v.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            if !text.is_empty() {
                parts.push(format!("[{name}]\n{text}"));
            }
        }
        if parts.is_empty() && self.covered > 0 {
            parts
                .push("[M0]\nOlder history archived. Use conversation_search for evidence.".into());
        }
        parts.join("\n")
    }
}
impl CompactionManager {
    pub(in super::super) fn has_readable_history(&self) -> bool {
        self.active_summary
            .as_ref()
            .is_none_or(|s| s.openai_encrypted_content.is_none())
    }
    fn adaptive_index(&self) -> Index {
        self.index
            .as_deref()
            .and_then(|s| serde_json::from_str::<Index>(s).ok())
            .filter(|i| {
                i.version == 2
                    && i.covered == self.compacted_count
                    && (i.tree.len() == 0 || i.tree.valid(i.covered))
            })
            .unwrap_or_else(|| Index {
                version: 2,
                covered: self.compacted_count,
                legacy: self
                    .active_summary
                    .as_ref()
                    .map(|s| s.text.clone())
                    .unwrap_or_default(),
                tree: Default::default(),
                reduced: vec![],
                distant: vec![],
                snapshot: String::new(),
            })
    }
    pub(in super::super) fn restore_receipts(&mut self) {
        self.receipts.published =
            if self.adaptive_enabled() && self.compaction_config.adaptive.tool_reduction {
                {
                    let i = self.adaptive_index();
                    self.schedule.bookmark = i.distant;
                    i.reduced
                }
            } else {
                vec![]
            };
    }
    pub fn queue_reduction(&mut self, tags: Vec<String>) -> usize {
        if !self.adaptive_enabled()
            || !self.compaction_config.adaptive.agent_reduction
            || !self.compaction_config.adaptive.tool_reduction
        {
            return 0;
        }
        let r = &mut self.receipts;
        let before = r.queue.len();
        for tag in tags {
            if r.queue.len() < 256 && !r.queue.contains(&tag) && !r.published.contains(&tag) {
                r.queue.push(tag);
            }
        }
        r.queue.len() - before
    }
    pub fn reduction_status(&self) -> String {
        if !self.adaptive_enabled() || !self.compaction_config.adaptive.tool_reduction {
            return "Tool reduction disabled".into();
        }
        format!(
            "{} published, {} queued until next safe request boundary{}",
            self.receipts.published.len(),
            self.receipts.queue.len(),
            if self.compaction_config.adaptive.cache_aware {
                " (cache-aware)"
            } else {
                ""
            }
        )
    }
    pub(in super::super) fn reduced_chars(&self, all: &[Message]) -> usize {
        if self.receipts.published.is_empty() {
            return 0;
        }
        let tags: std::collections::HashSet<_> = self.receipts.published.iter().collect();
        recoverable_tool_tags(self.active_messages(all))
            .into_iter()
            .filter(|(tag, _)| tags.contains(tag))
            .map(|(_, saving)| saving)
            .sum()
    }
    pub(in super::super) fn project_receipts(&self, api: &mut [Message], all: &[Message]) {
        if self.receipts.published.is_empty() {
            return;
        }
        let start = api.len().saturating_sub(self.active_messages(all).len());
        reduction::apply(
            &mut api[start..],
            self.compacted_count,
            &self.receipts.published,
        );
    }
    pub(in super::super) fn reclaim_local(&mut self, all: &[Message]) {
        if self.pending_task.is_some() || self.last_compaction.is_some() {
            return;
        }
        let policy = &self.compaction_config.adaptive;
        use scheduler::Pass;
        let pressure = matches!(
            self.schedule.pass,
            Pass::Execute | Pass::Force | Pass::Emergency
        ) || self.should_compact_with(all);
        let queued = !self.receipts.queue.is_empty();
        if !pressure && (!queued || (policy.cache_aware && self.schedule.pass != Pass::Tools)) {
            return;
        }
        let active = self.active_messages(all);
        let mut tags = self.receipts.published.clone();
        if policy.tool_reduction {
            if pressure {
                let window = self.calibrated_char_budget(self.token_budget) / CHARS_PER_TOKEN;
                let now = reduction::distant(active, window);
                if self.schedule.pass == Pass::Emergency {
                    tags.extend(reduction::plan(active, self.compacted_count, &[]));
                } else {
                    let old: std::collections::HashSet<_> = self.schedule.bookmark.iter().collect();
                    tags.extend(now.iter().filter(|tag| old.contains(tag)).cloned());
                }
                self.schedule.bookmark = now;
            }
            if queued {
                tags.extend(reduction::plan(
                    active,
                    self.compacted_count,
                    &self.receipts.queue,
                ));
            }
            tags.sort();
            tags.dedup();
        }
        let mut index = self.adaptive_index();
        let mut tail = active.to_vec();
        let saved = reduction::apply(&mut tail, self.compacted_count, &tags);
        let before = self.effective_token_count_with(all);
        let net = saved.saturating_sub(self.reduced_chars(all));
        let old = self
            .active_summary
            .as_ref()
            .map(|s| s.text.as_str())
            .unwrap_or_default();
        let mut text = old.to_owned();
        if pressure
            && index.tree.len() > 0
            && before.saturating_sub(net / CHARS_PER_TOKEN) > capacity(self.token_budget) * 3 / 5
        {
            let limit = history_budget(
                self,
                &self.compaction_config,
                self.token_budget,
                chars(&tail),
            );
            let next = index.project(&self.compaction_config, limit, true);
            if next.chars().count() < old.chars().count() {
                text = next;
            } else {
                index = self.adaptive_index();
            }
        }
        if net == 0 && text == old {
            return;
        }
        index.distant = self.schedule.bookmark.clone();
        index.reduced = tags;
        let Ok(raw) = serde_json::to_string(&index) else {
            return;
        };
        self.receipts.published = index.reduced;
        self.receipts
            .queue
            .retain(|tag| !self.receipts.published.contains(tag));
        self.index = Some(raw);
        self.active_summary = Some(Summary {
            text,
            openai_encrypted_content: None,
            covers_up_to_turn: self.compacted_count,
            original_turn_count: self.compacted_count,
        });
        self.clear_observed_input_tokens();
        let after = self.effective_token_count_with(all);
        self.last_compaction = Some(CompactionEvent {
            trigger: "adaptive-reclaim".into(),
            pre_tokens: Some(before as u64),
            post_tokens: Some(after as u64),
            tokens_saved: Some(before.saturating_sub(after) as u64),
            duration_ms: None,
            messages_dropped: None,
            messages_compacted: Some(0),
            summary_chars: Some(self.summary_chars()),
            active_messages: Some(active.len()),
        });
    }
    pub fn rebuild_with(
        &mut self,
        all: &[Message],
        provider: Arc<dyn Provider>,
        range: Option<(usize, usize)>,
    ) -> Result<(), String> {
        if !self.adaptive_enabled() {
            return Err("Rebuild requires readable history".into());
        }
        let (from, to) = range.unwrap_or((1, self.compacted_count));
        if from == 0 || from > to || to > self.compacted_count || self.compacted_count > all.len() {
            return Err("Expected an inclusive range inside the compacted prefix".into());
        }
        let range = from - 1..to;
        if range != (0..self.compacted_count) {
            let mut tree = self.adaptive_index().tree;
            if !tree.truncate_from(to) || !tree.truncate_from(range.start) {
                return Err("Use complete summary-unit boundaries".into());
            }
        }
        if all[range.clone()]
            .iter()
            .flat_map(|m| &m.content)
            .any(|b| match b {
                ContentBlock::OpenAICompaction { .. } => true,
                ContentBlock::ToolResult { content, .. } => {
                    content.contains(crate::message::TOOL_OUTPUT_MISSING_TEXT)
                        || content.contains(" chars truncated for context recovery]")
                        || content.starts_with("[Tool result reduced")
                }
                _ => false,
            })
        {
            return Err("Original evidence unavailable; keeping existing summaries".into());
        }
        self.start_adaptive(all, provider, true, Some(range))
    }
    pub(in super::super) fn start_adaptive(
        &mut self,
        all: &[Message],
        provider: Arc<dyn Provider>,
        manual: bool,
        rebuild: Option<std::ops::Range<usize>>,
    ) -> Result<(), String> {
        if self.pending_task.is_some() {
            return Err("Compaction already in progress".into());
        }
        let cfg = self.compaction_config.clone();
        let shadow = cfg.strategy == "shadow";
        if !manual && self.schedule.pass == scheduler::Pass::Tools {
            return Ok(());
        }
        let preview = shadow
            || (!manual
                && self.schedule.pass == scheduler::Pass::Defer
                && !self.should_compact_with(all));
        let _ = self.effective_token_count_with(all);
        let scope = if cfg.adaptive.persist_previews && rebuild.is_none() {
            self.schedule.scope.clone()
        } else {
            None
        };
        if !manual
            && (self.stage.retry.is_some_and(|t| Instant::now() < t)
                || preview
                    && (self.context_usage_with(all) < cfg.adaptive.prepare_threshold
                        || self.stage.warmed >= all.len()))
        {
            return Ok(());
        }
        let offset = self.compacted_count;
        let mut index = self.adaptive_index();
        let active = self.active_messages(all);
        let (base, input, keep) = match &rebuild {
            Some(r) => (r.start, &all[r.clone()], 0),
            None => (offset, active, cfg.keep_recent_turns.max(1)),
        };
        let mut ranges = hierarchical_ranges(input, cfg.chunk_tokens, keep);
        if rebuild.is_none() {
            let mut cap = input.len().saturating_sub(MIN_TURNS_TO_KEEP);
            if !manual && !preview && matches!(self.mode, crate::config::CompactionMode::Semantic) {
                cap = cap.min(self.semantic_cutoff(active));
            }
            if ranges.last().is_some_and(|r| r.end > cap) {
                let safe = hierarchical_ranges(input, 0, keep)
                    .into_iter()
                    .map(|r| r.end)
                    .take_while(|end| *end <= cap)
                    .last()
                    .unwrap_or(0);
                ranges = hierarchical_ranges(&input[..safe], cfg.chunk_tokens, 0);
            }
        }
        if preview
            && ranges.last().is_some_and(|r| {
                chars(&input[r.clone()]) < cfg.chunk_tokens.saturating_mul(CHARS_PER_TOKEN)
            })
        {
            ranges.pop();
        }
        let Some(end) = ranges.last().map(|r| r.end) else {
            return if manual {
                Err("No complete unprotected turns".into())
            } else {
                Ok(())
            };
        };
        let source = input[..end].to_vec();
        let advance = if rebuild.is_some() { 0 } else { end };
        let covered = offset + advance;
        let mut tail = active[advance..].to_vec();
        let remaining = recoverable_tool_tags(&tail);
        index.distant = self
            .schedule
            .bookmark
            .iter()
            .filter(|t| remaining.iter().any(|(tag, _)| tag == *t))
            .cloned()
            .collect();
        index
            .reduced
            .retain(|t| remaining.iter().any(|(tag, _)| tag == t));
        reduction::apply(&mut tail, covered, &index.reduced);
        let limit = history_budget(self, &cfg, self.token_budget, chars(&tail));
        let cache = self.stage.adaptive_cache.clone();
        let label = if rebuild.is_some() {
            "adaptive-rebuild"
        } else if shadow {
            "shadow-preview"
        } else if preview {
            "adaptive-preview"
        } else if manual {
            "manual"
        } else {
            self.mode_trigger_label()
        };
        if rebuild.is_some() {
            self.stage.rebuild = Some((
                offset,
                fingerprint(&all[..offset]).map_err(|e| e.to_string())?,
            ));
        } else {
            self.stage.pending = Some((
                offset,
                fingerprint(&source).map_err(|e| e.to_string())?,
                preview,
            ));
        }
        self.stage.warmed = all.len();
        self.pending_cutoff = advance;
        self.pending_trigger = Some(label.into());
        if covered == base + end {
            index.snapshot = work::snapshot(&all[..covered]);
        }
        self.pending_task = crate::runtime_activity::spawn(async move {
            let start = Instant::now();
            let work = async {
                let model = route::resolve(
                    provider,
                    cfg.model.as_deref(),
                    cfg.reasoning_effort.as_deref(),
                )?;
                let mut replacement = tree::Tree::default();
                let target = if rebuild.is_some() {
                    &mut replacement
                } else {
                    &mut index.tree
                };
                for r in ranges {
                    let references = target.references();
                    let block = &source[r.clone()];
                    let mut key = Sha256::new();
                    key.update(b"adaptive-2");
                    // Provider timestamps and elapsed tool times can change after session replay.
                    for m in block {
                        serde_json::to_writer(&mut key, &(&m.role, &m.content))?;
                    }
                    key.update(model.runtime_display_name().as_bytes());
                    key.update(format!(
                        "{:?}:{:?}",
                        model.serving_provider(),
                        model.credential_mode()
                    ));
                    key.update(model.context_window().to_le_bytes());
                    key.update(references.as_bytes());
                    key.update(format!(
                        "{}:{}:{:?}",
                        model.name(),
                        model.model(),
                        model.reasoning_effort()
                    ));
                    let key: Key = key.finalize().into();
                    let hit = if rebuild.is_some() {
                        None
                    } else {
                        let memory = cache.lock().unwrap().get(&key).cloned();
                        memory.or_else(|| {
                            scope
                                .as_deref()
                                .and_then(|id| preview_store::load(id, &key))
                                .filter(|units| {
                                    let cuts = hierarchical_ranges(block, 0, 0);
                                    units.last().is_some_and(|(end, _)| *end == block.len())
                                        && units.iter().all(|(stop, _)| {
                                            cuts.iter().any(|cut| cut.end == *stop)
                                        })
                                })
                        })
                    };
                    let units = if let Some(hit) = hit {
                        hit
                    } else {
                        let units = tiers::adaptive(model.clone(), block, &references).await?;
                        if let Some(id) = scope.as_deref() {
                            preview_store::save(id, &key, &units);
                        }
                        if rebuild.is_none() {
                            let mut map = cache.lock().unwrap();
                            if map.len() >= 256 {
                                map.clear();
                            }
                            map.insert(key, units.clone());
                        }
                        units
                    };
                    let mut cursor = 0;
                    for (stop, digest) in units {
                        anyhow::ensure!(
                            stop > cursor && stop <= block.len(),
                            "invalid summary boundary"
                        );
                        target.push(base + r.start + cursor, base + r.start + stop, digest);
                        cursor = stop;
                    }
                    anyhow::ensure!(cursor == block.len(), "incomplete history");
                }
                if let Some(r) = rebuild.as_ref() {
                    if r.start == 0 && r.end == covered {
                        index.tree = replacement;
                        index.legacy.clear();
                    } else {
                        anyhow::ensure!(
                            index.tree.splice(r.start, r.end, replacement),
                            "cannot replace this history range"
                        );
                    }
                }
                index.covered = covered;
                let text = index.project(&cfg, limit, rebuild.is_some());
                crate::logging::info(&format!(
                    "[compaction] {label} nodes={} source={} target_chars={limit} summary_chars={}",
                    index.tree.len(),
                    source.len(),
                    text.chars().count()
                ));
                Ok(CompactionResult {
                    hierarchy: Some(serde_json::to_string(&index)?),
                    summary_text: text,
                    openai_encrypted_content: None,
                    covers_up_to_turn: covered,
                    duration_ms: start.elapsed().as_millis() as u64,
                    summarized_messages: end,
                })
            };
            let result = tokio::time::timeout(Duration::from_secs(cfg.summary_timeout_secs), work)
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("adaptive compaction timeout")));
            crate::bus::Bus::global().publish(crate::bus::BusEvent::CompactionFinished);
            result
        });
        Ok(())
    }
}
