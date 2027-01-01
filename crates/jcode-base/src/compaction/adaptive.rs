//! Budgeted projection. Source messages are immutable; only the inference copy
//! can contain reduced receipts. Publishing an index is separate from preparing it.
use super::*;
use crate::config::CompactionConfig;

#[derive(Default)]
pub(in super::super) struct Receipts {
    published: Vec<String>,
    pub(in super::super) queue: Vec<String>,
}

use scheduler::{Pass, capacity};

impl Index {
    pub(super) fn project(
        &mut self,
        cfg: &CompactionConfig,
        limit: usize,
        refresh: bool,
    ) -> String {
        let policy = &cfg.adaptive;
        let anchors = self.tree.anchors();
        // Keep the legacy summary (it may have no searchable source), task,
        // progress and active anchors even when they exceed the soft target.
        let mut state = Vec::new();
        let mut optional = Vec::new();
        for line in self.snapshot.lines() {
            if line.starts_with("File operations: ") || line.starts_with("Tools: ") {
                optional.push(line);
            } else {
                state.push(line);
            }
        }
        // Each state item pays for its preceding newline. When history is
        // present it also pays for the separator before W0.
        let legacy = if self.legacy.is_empty() {
            0
        } else {
            "[M0]\n".len() + self.legacy.len()
        };
        let mut state_cost = "[W0]".len() + state.iter().map(|s| s.len() + 1).sum::<usize>();
        if !anchors.is_empty() {
            state_cost += anchors.len() + 1;
        }
        let state_limit = limit.saturating_sub(legacy + usize::from(legacy > 0));
        for line in optional {
            if state_cost + line.len() < state_limit {
                state.push(line);
                state_cost += line.len() + 1;
            }
        }
        if !anchors.is_empty() {
            state.push(&anchors);
        }
        let history = if state.is_empty() {
            limit
        } else {
            limit.saturating_sub(state_cost + 1)
        };
        let budget = history.saturating_sub(if legacy > 0 {
            legacy + 1
        } else {
            "[M0]\n".len()
        });
        let frozen_len = self.tree.frozen_len();
        let freeze = refresh || !policy.cache_aware || frozen_len == 0 || frozen_len > budget;
        let (frozen, delta) = self
            .tree
            .adaptive(budget, freeze, policy.decay, policy.archive);
        let mut parts = Vec::new();
        let m0 = [self.legacy.as_str(), &frozen]
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if !m0.is_empty() {
            parts.push(format!("[M0]\n{m0}"));
        }
        if !delta.is_empty() {
            parts.push(format!("[M1]\n{delta}"));
        }
        if !state.is_empty() {
            parts.push(format!("[W0]\n{}", state.join("\n")));
        }
        let archived = "[M0]\nOlder history archived. Use conversation_search for evidence.";
        if parts.is_empty() && self.covered > 0 && archived.len() <= limit {
            return archived.into();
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
    pub(in super::super) fn install_index(&mut self, index: Option<Index>) {
        self.retention = index
            .as_ref()
            .map(|i| i.tree.suggestions())
            .unwrap_or_default();
        self.index = index
            .as_ref()
            .map(|i| serde_json::to_string(i).expect("serializable history index"));
        self.receipts.published.clear();
        self.schedule.bookmark.clear();
        if let Some(index) = index {
            self.receipts.published = index.reduced;
            self.schedule.bookmark = index.distant;
        }
        self.receipts.queue.clear();
    }

    /// Compute savings on the two complete views. An already reduced receipt
    /// in the new summary prefix must not be charged a second time.
    pub(in super::super) fn project_history(
        &mut self,
        all: &[Message],
        index: &mut Index,
        manual: bool,
    ) -> Option<String> {
        let tail = all.get(index.covered..)?;
        let cfg = &self.compaction_config;
        let limit = capacity(self.token_budget);
        let mut remaining = ActiveCharEstimate::from_messages(tail).value();
        if cfg.adaptive.tool_reduction {
            let candidates = recoverable_tool_tags(tail);
            if index.covered == self.compacted_count {
                self.receipts
                    .queue
                    .retain(|tag| candidates.iter().any(|(id, _)| id == tag));
            }
            index.distant = self
                .schedule
                .bookmark
                .iter()
                .filter(|t| candidates.iter().any(|(id, _)| id == *t))
                .cloned()
                .collect();
            index.reduced.clear();
            for (tag, saving) in candidates {
                if saving > 0
                    && (self.receipts.published.contains(&tag)
                        || self.receipts.queue.contains(&tag)
                        || self.schedule.eligible.contains(&tag))
                {
                    remaining = remaining.saturating_sub(saving);
                    index.reduced.push(tag);
                }
            }
        } else {
            index.reduced.clear();
            index.distant.clear();
        }
        let overhead = estimate_compaction_tokens(None, 0, self.token_budget);
        let target = (limit as f32 * cfg.target_ratio) as usize;
        let wrapper = "## Previous Conversation Summary\n\n\n\n---\n\n".len();
        let budget = self
            .calibrated_char_budget(target.saturating_sub(overhead))
            .saturating_sub(remaining + wrapper);
        let text = index.project(cfg, budget, manual || self.schedule.pass == Pass::Emergency);
        if manual {
            return Some(text);
        }
        let before = self
            .active_message_chars_with(all)
            .saturating_sub(self.reduced_chars(all))
            + self.summary_chars();

        let before = before + usize::from(self.summary_chars() > 0) * wrapper;
        let saved =
            before.saturating_sub(remaining + text.len() + usize::from(!text.is_empty()) * wrapper);
        let minimum = if cfg.adaptive.cache_aware && self.schedule.pass != Pass::Emergency {
            16_000.max(limit / 10)
        } else {
            1
        };
        (self.scale_payload(saved / CHARS_PER_TOKEN) >= minimum).then_some(text)
    }

    pub(in super::super) fn reclaim_local(&mut self, all: &[Message]) {
        if self.pending_task.is_some() || self.last_compaction.is_some() {
            return;
        }
        let pass = self.schedule.pass;
        if pass == Pass::Defer {
            return;
        }
        let active = self.active_messages(all);
        if self.compaction_config.adaptive.tool_reduction && pass != Pass::Tools {
            let window = self.calibrated_char_budget(self.token_budget) / CHARS_PER_TOKEN;
            let now = reduction::distant(active, window);
            self.schedule.eligible = if pass == Pass::Emergency {
                reduction::plan(active, self.compacted_count, &[])
            } else {
                now.iter()
                    .filter(|tag| self.schedule.bookmark.contains(tag))
                    .cloned()
                    .collect()
            };
            self.schedule.bookmark = now;
        }
        // Ordinary publication is owned by the historian, even when local
        // reductions are ready. Only urgent or explicitly tool-only passes
        // can publish here.
        if !matches!(pass, Pass::Emergency | Pass::Tools) {
            return;
        }
        self.publish_local(all);
    }

    fn publish_local(&mut self, all: &[Message]) {
        let mut index = self.adaptive_index();
        let Some(text) = self.project_history(all, &mut index, false) else {
            return;
        };
        let before = self.effective_token_count_with(all);
        let active = self.active_messages(all);
        self.install_index(Some(index));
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
        let pass = self.schedule.pass;
        if !manual && !shadow && matches!(pass, Pass::Defer | Pass::Tools | Pass::Emergency) {
            return Ok(());
        }
        let preview = shadow || (!manual && matches!(pass, Pass::Prepare | Pass::Ready));
        let scope = if cfg.adaptive.persist_previews && rebuild.is_none() {
            self.schedule.scope.clone()
        } else {
            None
        };
        if !manual
            && (self.stage.retry.is_some_and(|t| Instant::now() < t)
                || shadow && self.context_usage_with(all) < cfg.adaptive.prepare_threshold)
        {
            return Ok(());
        }
        let offset = self.compacted_count;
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
            && pass != Pass::Ready
            && ranges.last().is_some_and(|r| {
                chars(&input[r.clone()]) < cfg.chunk_tokens.saturating_mul(CHARS_PER_TOKEN)
            })
        {
            ranges.pop();
        }
        let Some(end) = ranges.last().map(|r| r.end) else {
            if manual {
                return Err("No complete unprotected turns".into());
            }
            if !preview {
                self.publish_local(all);
            }
            return Ok(());
        };
        if preview && self.stage.warmed >= offset + end {
            return Ok(());
        }
        let mut index = self.adaptive_index();
        let source = input[..end].to_vec();
        let advance = if rebuild.is_some() { 0 } else { end };
        let covered = offset + advance;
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
        self.stage.pending = Some(if rebuild.is_some() {
            Pending::Rebuild {
                end: offset,
                key: fingerprint(&all[..offset]).map_err(|e| e.to_string())?,
            }
        } else {
            Pending::History {
                offset,
                key: fingerprint(&source).map_err(|e| e.to_string())?,
                kind: if preview {
                    Job::Preview
                } else if manual {
                    Job::Manual
                } else {
                    Job::Publish
                },
            }
        });
        self.stage.warmed = covered;
        self.pending_cutoff = advance;
        self.pending_trigger = Some(label.into());
        if rebuild.is_some() && covered == base + end {
            index.snapshot = work::snapshot(&all[..covered]);
        }
        let activity = self.schedule.scope.as_deref().map(activity::Running::start);
        self.pending_task = crate::runtime_activity::spawn(async move {
            let total = ranges.len();
            if let Some(status) = &activity {
                status.progress(0, total);
            }
            let per_block = Duration::from_secs(cfg.summary_timeout_secs.clamp(1, 1800));
            // Bound one background pass even when each individual request is healthy.
            let budget = if manual {
                Duration::from_secs(1800)
            } else {
                (per_block * 4).min(Duration::from_secs(600)).max(per_block)
            };
            let deadline = tokio::time::Instant::now() + budget;
            let mut timed_out = false;
            let mut interrupted = false;
            let can_publish_prefix = !preview && !manual && rebuild.is_none();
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
                let mut completed = 0;
                let mut generated = 0;
                for (i, r) in ranges.into_iter().enumerate() {
                    // Cached blocks do not count towards the request batch. A
                    // projection below the savings floor can extend next pass.
                    if can_publish_prefix && generated >= 4 {
                        break;
                    }
                    // timeout_at polls a ready future even past its deadline.
                    // Do not start another request after the batch budget expires.
                    if tokio::time::Instant::now() >= deadline {
                        timed_out = true;
                        interrupted = true;
                        if can_publish_prefix && completed > 0 {
                            break;
                        }
                        anyhow::bail!("adaptive batch timeout");
                    }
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
                        let request = tiers::adaptive(
                            model.clone(),
                            block,
                            &references,
                            cfg.adaptive.selective_forgetting && !preview,
                        );
                        let until = deadline.min(tokio::time::Instant::now() + per_block);
                        let response = tokio::time::timeout_at(until, request).await;
                        timed_out = response.is_err();
                        let units = match response
                            .unwrap_or_else(|_| Err(anyhow::anyhow!("adaptive block timeout")))
                        {
                            Ok(units) => units,
                            Err(err) => {
                                interrupted = true;
                                crate::logging::warn(&format!(
                                    "[compaction] adaptive block {}/{} failed (timeout={}, completed_messages={})",
                                    i + 1,
                                    total,
                                    timed_out,
                                    completed
                                ));
                                if can_publish_prefix && completed > 0 {
                                    break;
                                }
                                return Err(err);
                            }
                        };
                        generated += 1;
                        if rebuild.is_none() {
                            // Never cache an authorization to modify source history,
                            // even in the in-process cache that bypasses serde.
                            let mut checkpoint = units.clone();
                            for (_, digest) in &mut checkpoint {
                                digest.meta.retention = tiers::Retention::Keep;
                            }
                            if let Some(id) = scope.as_deref() {
                                preview_store::save(id, &key, &checkpoint);
                            }
                            let mut map = cache.lock().unwrap();
                            if map.len() >= 256 && !map.contains_key(&key) {
                                if let Some(old) = map.keys().next().copied() {
                                    map.remove(&old);
                                }
                            }
                            map.insert(key, checkpoint);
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
                    completed = r.end;
                    if let Some(status) = &activity {
                        status.progress(i + 1, total);
                    }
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
                let covered = if rebuild.is_some() {
                    covered
                } else {
                    offset + completed
                };
                index.covered = covered;
                Ok(CompactionResult {
                    hierarchy: Some(index),
                    summary_text: String::new(),
                    openai_encrypted_content: None,
                    covers_up_to_turn: covered,
                    duration_ms: start.elapsed().as_millis() as u64,
                    summarized_messages: completed,
                })
            };
            let result = work.await;
            if (result.is_err() || interrupted)
                && let Some(status) = &activity
            {
                status.failed(timed_out);
            }
            crate::bus::Bus::global().publish(crate::bus::BusEvent::CompactionFinished);
            result
        });
        Ok(())
    }
}
