use super::*;

impl Cache {
    fn landed(&self, epoch: u64) -> Option<bool> {
        self.staged
            .iter()
            .find(|publication| publication.epoch == epoch)
            .map(|publication| publication.result.is_ok())
    }

    fn publish_front(&mut self) {
        let publication = self.staged.pop_front().expect("staged source epoch");
        let error = match publication.result {
            Ok(value) => {
                self.previous = Some(value);
                None
            }
            Err(error) => Some(error),
        };
        let withheld = self.pending_epoch.is_some() || !self.staged.is_empty();
        let tag = if withheld {
            "Loading"
        } else if error.is_some() {
            "Failure"
        } else {
            "Success"
        };
        self.value = json!({"_tag":tag,"stale":tag != "Success" && self.previous.is_some()});
        if let Some(value) = &self.previous {
            self.value["value"] = value.clone();
        }
        if let Some(error) = error {
            self.value["error"] = encode(&error);
        }
    }
}

impl<S> Inner<S> {
    // Sources freeze their ownership when staged. Only still-pending fetches
    // transfer barriers; later epochs cannot extend an earlier cohort.
    pub(super) fn release_overlays(
        &mut self,
        committed: Option<(u64, u64)>,
        failed_task: Option<u64>,
        completed_source: Option<&str>,
    ) {
        let mut through: BTreeMap<u64, u64> = committed.into_iter().collect();
        let mut accepted = BTreeSet::new();
        let mut failed: BTreeSet<u64> = failed_task.into_iter().collect();
        for overlay in &self.overlays {
            if failed.contains(&overlay.task) {
                continue;
            }
            let mut ready = !overlay.work_pending;
            let mut rejected = false;
            for (key, epochs) in &overlay.fetches {
                for epoch in epochs {
                    match self.cache.get(key).and_then(|cache| cache.landed(*epoch)) {
                        Some(true) => {}
                        Some(false) => rejected = true,
                        None => ready = false,
                    }
                }
            }
            if rejected {
                failed.insert(overlay.task);
            } else if ready {
                accepted.insert(overlay.task);
                through
                    .entry(overlay.scope)
                    .and_modify(|task| *task = (*task).max(overlay.task))
                    .or_insert(overlay.task);
            }
        }
        let released = |overlay: &Overlay<S>, through: &BTreeMap<u64, u64>| {
            failed.contains(&overlay.task)
                || through
                    .get(&overlay.scope)
                    .is_some_and(|task| overlay.task <= *task)
        };
        // A shared epoch merges owners transitively. Earlier source epochs also
        // block later ones, but a later epoch never blocks an earlier owner.
        loop {
            let blocked = self.overlays.iter().find(|overlay| {
                !failed.contains(&overlay.task)
                    && !committed
                        .is_some_and(|(scope, task)| overlay.scope == scope && overlay.task <= task)
                    && released(overlay, &through)
                    && overlay.fetches.iter().any(|(key, epochs)| {
                        let last = epochs.last().expect("owned source epoch");
                        self.cache.get(key).is_some_and(|cache| {
                            cache.staged.iter().take_while(|p| p.epoch <= *last).any(
                                |publication| {
                                    self.overlays.iter().any(|owner| {
                                        !released(owner, &through)
                                            && owner.fetches.get(key).is_some_and(|owned| {
                                                owned.contains(&publication.epoch)
                                            })
                                    })
                                },
                            )
                        })
                    })
            });
            let Some(blocked) = blocked else { break };
            let scope = blocked.scope;
            let boundary = blocked.task;
            for overlay in &self.overlays {
                if overlay.scope == scope && overlay.task >= boundary {
                    accepted.remove(&overlay.task);
                }
            }
            let ready = self
                .overlays
                .iter()
                .rev()
                .find(|overlay| overlay.scope == scope && accepted.contains(&overlay.task))
                .map(|overlay| overlay.task);
            let forced = committed
                .filter(|(owner, _)| *owner == scope)
                .map(|(_, task)| task);
            if let Some(task) = ready.into_iter().chain(forced).max() {
                through.insert(scope, task);
            } else {
                through.remove(&scope);
            }
        }
        // Touch only departing owners' sources and the just-settled source.
        // Consume consecutive ready epochs in order, within this one revision.
        let sources = self
            .overlays
            .iter()
            .filter(|overlay| released(overlay, &through))
            .flat_map(|overlay| overlay.fetches.keys().map(String::as_str))
            .chain(completed_source);
        for key in sources {
            let Some(cache) = self.cache.get_mut(key) else {
                continue;
            };
            while let Some(publication) = cache.staged.front() {
                if self.overlays.iter().any(|owner| {
                    !released(owner, &through)
                        && owner
                            .fetches
                            .get(key)
                            .is_some_and(|epochs| epochs.contains(&publication.epoch))
                }) {
                    break;
                }
                cache.publish_front();
            }
        }
        self.overlays.retain(|overlay| !released(overlay, &through));
    }
}
