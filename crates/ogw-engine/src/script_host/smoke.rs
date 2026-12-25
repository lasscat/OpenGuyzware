use ogw_script::{ScriptVm, VmYield};
use ogw_vfs::EngineGeneration;

use crate::fingerprint::Result;

use super::{SmokeRunReport, VfsScriptHost};

impl<'a> VfsScriptHost<'a> {
    /// Runs a deterministic headless dry-run smoke test starting from the disc's entry script,
    /// verifying IR execution, save-state serialization/restore, and real dialogue tracking.
    pub fn run_headless_smoke_test(&mut self, max_yields: usize) -> Result<SmokeRunReport> {
        let start_id = self.entry_script_id();
        let start_name = self
            .resolved_scripts
            .get(start_id)
            .map(|r| r.stem.clone())
            .unwrap_or_else(|| format!("#{start_id}"));

        let zz2 = self.zz2().clone();
        let zz3 = self.zz3().clone();
        let mut vm = ScriptVm::new(
            (!zz2.records.is_empty()).then_some(&zz2),
            (!zz3.records.is_empty()).then_some(&zz3),
        );
        vm.start_script(self, start_id)?;

        let mut choices_seen = 0usize;
        let mut final_yield = String::from("Continue");
        let mut saved_once = false;
        let mut save_roundtrip_ok = false;

        for _ in 0..max_yields {
            let y = vm.run_until_yield(self, 512)?;
            match y {
                VmYield::Dialogue { .. } => {
                    final_yield = "Dialogue".into();
                    if !saved_once {
                        let json = vm.snapshot().to_json()?;
                        let restored = ogw_script::VmState::from_json(&json)?;
                        save_roundtrip_ok = restored == vm.snapshot();
                        vm.restore(self, restored)?;
                        saved_once = true;
                    }
                }
                VmYield::Choice {
                    options,
                    is_debug_menu,
                    ..
                } => {
                    choices_seen += 1;
                    final_yield = if is_debug_menu {
                        "JumpMenu".into()
                    } else {
                        "Choice".into()
                    };
                    if !saved_once {
                        let json = vm.snapshot().to_json()?;
                        let restored = ogw_script::VmState::from_json(&json)?;
                        save_roundtrip_ok = restored == vm.snapshot();
                        vm.restore(self, restored)?;
                        saved_once = true;
                    }
                    if !options.is_empty() {
                        vm.choose(0)?;
                    } else {
                        break;
                    }
                }
                VmYield::OisChoice { options, .. } => {
                    choices_seen += 1;
                    final_yield = "OisChoice".into();
                    let _ = options;
                    vm.choose(0)?;
                }
                VmYield::Sos2TopicMenu { groups, .. } => {
                    choices_seen += 1;
                    final_yield = "Sos2TopicMenu".into();
                    if !groups.is_empty() {
                        vm.choose(0)?;
                    } else {
                        break;
                    }
                }
                VmYield::OisTsukkomi { .. } => {
                    choices_seen += 1;
                    final_yield = "OisTsukkomi".into();
                    vm.resolve_tsukkomi(true)?;
                }
                VmYield::MapSelect {
                    map_id, hide_flags, ..
                } => {
                    choices_seen += 1;
                    final_yield = format!("MapSelect({map_id})");
                    let target_stem = self
                        .tables
                        .map_csvs
                        .get(&map_id)
                        .and_then(|m| m.visible_places(&hide_flags).into_iter().next())
                        .map(|(_, p)| p.script_stem.clone());
                    vm.resolve_map_select(self, target_stem.as_deref())?;
                }
                VmYield::HennekoMapSelect { entries, .. } => {
                    choices_seen += 1;
                    final_yield = "HennekoMapSelect".into();
                    if !entries.is_empty() {
                        vm.resolve_henneko_map_select(self, 0)?;
                    } else {
                        break;
                    }
                }
                VmYield::AaaDialogue { .. } => {
                    final_yield = "AaaDialogue".into();
                }
                VmYield::AaaChoice { options, .. } => {
                    choices_seen += 1;
                    final_yield = "AaaChoice".into();
                    if !options.is_empty() {
                        vm.choose(0)?;
                    } else {
                        vm.resolve_aaa_timeout()?;
                    }
                }
                VmYield::Wait { .. } => {
                    final_yield = "Wait".into();
                }
                VmYield::Movie { filename, .. } => {
                    final_yield = format!("Movie({filename})");
                }
                VmYield::Halted => {
                    final_yield = "Halted".into();
                    break;
                }
                VmYield::StepLimitReached => {
                    final_yield = "StepLimitReached".into();
                    break;
                }
                VmYield::Continue => {}
            }
        }

        // Also smoke-step the first narrative scenario script (script #1 on Gen 1.1/2.0/2.1,
        // or entry_script_id on generations with explicit story entry points).
        let narrative_sid = if matches!(
            self.generation(),
            EngineGeneration::Gen1_0
                | EngineGeneration::Gen1_1b
                | EngineGeneration::Gen2_0b
                | EngineGeneration::Gen2_0c
                | EngineGeneration::Gen2_2
                | EngineGeneration::CpkAno
                | EngineGeneration::CpkSsb
        ) {
            start_id
        } else {
            1
        };
        if self.resolved_scripts().len() > narrative_sid && narrative_sid != start_id {
            vm.start_script(self, narrative_sid)?;
            for _ in 0..16 {
                match vm.run_until_yield(self, 256)? {
                    VmYield::Dialogue {
                        global_msg_id: Some(_),
                        ..
                    } => {
                        if !saved_once {
                            let json = vm.snapshot().to_json()?;
                            let restored = ogw_script::VmState::from_json(&json)?;
                            save_roundtrip_ok = restored == vm.snapshot();
                            vm.restore(self, restored)?;
                            saved_once = true;
                        }
                        break;
                    }
                    VmYield::Choice { options, .. } if !options.is_empty() => {
                        vm.choose(0)?;
                    }
                    VmYield::OisChoice { .. } | VmYield::Sos2TopicMenu { .. } => {
                        vm.choose(0)?;
                    }
                    VmYield::OisTsukkomi { .. } => {
                        vm.resolve_tsukkomi(true)?;
                    }
                    VmYield::MapSelect {
                        map_id, hide_flags, ..
                    } => {
                        let target_stem = self
                            .tables
                            .map_csvs
                            .get(&map_id)
                            .and_then(|m| m.visible_places(&hide_flags).into_iter().next())
                            .map(|(_, p)| p.script_stem.clone());
                        vm.resolve_map_select(self, target_stem.as_deref())?;
                    }
                    VmYield::HennekoMapSelect { entries, .. } if !entries.is_empty() => {
                        vm.resolve_henneko_map_select(self, 0)?;
                    }
                    VmYield::AaaChoice { options, .. } => {
                        if !options.is_empty() {
                            vm.choose(0)?;
                        } else {
                            vm.resolve_aaa_timeout()?;
                        }
                    }
                    VmYield::Halted | VmYield::StepLimitReached => break,
                    _ => {}
                }
            }
        }

        if !saved_once {
            let json = vm.snapshot().to_json()?;
            let restored = ogw_script::VmState::from_json(&json)?;
            save_roundtrip_ok = restored == vm.snapshot();
        }

        Ok(SmokeRunReport {
            start_script_id: start_id,
            start_script_name: start_name,
            steps_executed: vm.state().steps_executed,
            scripts_visited: self.scripts_loaded.clone(),
            dialogues_seen: self.dialogue_count,
            choices_seen,
            bgm_events: self.bgm_count,
            se_events: self.se_count,
            layer_events: self.layer_count,
            portrait_events: self.portrait_count,
            movie_events: self.movie_count,
            read_messages_recorded: vm.state().read_messages.len(),
            save_state_roundtrip_ok: save_roundtrip_ok,
            final_yield,
        })
    }
}
