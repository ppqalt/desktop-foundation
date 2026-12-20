use super::{Device, Event, Kind, Notify};
use crate::{Result, invalid};
use libpulse_binding as pulse;
use pulse::{
    callbacks::ListResult,
    context::{
        Context, FlagSet, State,
        subscribe::{Facility, InterestMaskSet, Operation},
    },
    mainloop::threaded::Mainloop,
    volume::ChannelVolumes,
};

pub(super) struct Pulse {
    context: Context,
    mainloop: Mainloop,
    notify: Notify,
}
impl Pulse {
    pub fn connect(notify: Notify) -> Result<Self> {
        let mut mainloop =
            Mainloop::new().ok_or_else(|| invalid("Cannot create audio mainloop"))?;
        let mut context = Context::new(&mainloop, "Desktop Foundation audio")
            .ok_or_else(|| invalid("Cannot create audio connection"))?;
        let event = notify.clone();
        context.set_state_callback(Some(Box::new(move || event.push(Event::StateChanged))));
        let event = notify.clone();
        context.set_subscribe_callback(Some(Box::new(move |facility, operation, index| {
            if let (Some(facility), Some(operation)) = (facility, operation) {
                event.push(Event::Changed(facility, operation, index));
            }
        })));
        context
            .connect(None, FlagSet::NOAUTOSPAWN, None)
            .map_err(|e| invalid(format!("PulseAudio: {e:?}")))?;
        mainloop
            .start()
            .map_err(|e| invalid(format!("PulseAudio: {e:?}")))?;
        Ok(Self {
            context,
            mainloop,
            notify,
        })
    }
    pub fn state(&mut self) -> State {
        self.mainloop.lock();
        let state = self.context.get_state();
        self.mainloop.unlock();
        state
    }
    pub fn subscribe(&mut self) {
        self.mainloop.lock();
        self.context.subscribe(
            InterestMaskSet::SINK
                | InterestMaskSet::SOURCE
                | InterestMaskSet::SINK_INPUT
                | InterestMaskSet::SERVER
                | InterestMaskSet::CARD,
            |_| {},
        );
        self.mainloop.unlock();
    }
    pub fn server(&mut self) {
        let event = self.notify.clone();
        self.mainloop.lock();
        self.context.introspect().get_server_info(move |info| {
            event.push(Event::Server(
                info.default_sink_name.as_deref().unwrap_or("").to_owned(),
                info.default_source_name.as_deref().unwrap_or("").to_owned(),
            ))
        });
        self.mainloop.unlock();
    }
    pub fn query(&mut self, kind: Kind, index: Option<u32>, generation: u64) {
        let event = self.notify.clone();
        let complete = index.is_none();
        self.mainloop.lock();
        let introspect = self.context.introspect();
        match kind {
            Kind::Output => {
                let callback =
                    move |result: ListResult<&pulse::context::introspect::SinkInfo>| match result {
                        ListResult::Item(info) => event.push(Event::Record(
                            Kind::Output,
                            generation,
                            Box::new(Device::endpoint(
                                info.index,
                                info.name.as_deref(),
                                info.description.as_deref(),
                                info.active_port
                                    .as_ref()
                                    .and_then(|p| p.description.as_deref()),
                                info.volume,
                                info.mute,
                            )),
                        )),
                        ListResult::End if complete => event.push(Event::Complete(Kind::Output)),
                        ListResult::Error => event.push(Event::QueryFailed(Kind::Output)),
                        _ => {}
                    };
                if let Some(index) = index {
                    introspect.get_sink_info_by_index(index, callback);
                } else {
                    introspect.get_sink_info_list(callback);
                }
            }
            Kind::Input => {
                let callback = move |result: ListResult<
                    &pulse::context::introspect::SourceInfo,
                >| match result {
                    ListResult::Item(info) => event.push(Event::Record(
                        Kind::Input,
                        generation,
                        Box::new(Device::endpoint(
                            info.index,
                            info.name.as_deref(),
                            info.description.as_deref(),
                            info.active_port
                                .as_ref()
                                .and_then(|p| p.description.as_deref()),
                            info.volume,
                            info.mute,
                        )),
                    )),
                    ListResult::End if complete => event.push(Event::Complete(Kind::Input)),
                    ListResult::Error => event.push(Event::QueryFailed(Kind::Input)),
                    _ => {}
                };
                if let Some(index) = index {
                    introspect.get_source_info_by_index(index, callback);
                } else {
                    introspect.get_source_info_list(callback);
                }
            }
            Kind::Application => {
                let callback = move |result: ListResult<
                    &pulse::context::introspect::SinkInputInfo,
                >| match result {
                    ListResult::Item(info) => {
                        let name = info
                            .proplist
                            .get_str("application.name")
                            .or_else(|| info.proplist.get_str("application.process.binary"))
                            .unwrap_or_else(|| "Application".into());
                        let serial = info.proplist.get_str("object.serial").unwrap_or_default();
                        let node = info.proplist.get_str("node.name").unwrap_or_default();
                        if !serial.is_empty()
                            && serial.len() <= 32
                            && serial.bytes().all(|b| b.is_ascii_digit())
                            && !name.to_ascii_lowercase().contains("easy effects")
                            && !name.to_ascii_lowercase().contains("easyeffects")
                            && !node.starts_with("ee_")
                            && !node.starts_with("easyeffects")
                        {
                            let label = info
                                .proplist
                                .get_str("media.name")
                                .filter(|s| !s.is_empty() && s != &name)
                                .map_or_else(
                                    || name.clone(),
                                    |detail| format!("{name} · {detail}"),
                                );
                            let mut device = Device::endpoint(
                                info.index,
                                Some(&name),
                                Some(&name),
                                Some(&label),
                                info.volume,
                                info.mute,
                            );
                            device.serial = serial;
                            event.push(Event::Record(
                                Kind::Application,
                                generation,
                                Box::new(device),
                            ));
                        } else {
                            event.push(Event::Removed(Kind::Application, info.index));
                        }
                    }
                    ListResult::End if complete => event.push(Event::Complete(Kind::Application)),
                    ListResult::Error => event.push(Event::QueryFailed(Kind::Application)),
                    _ => {}
                };
                if let Some(index) = index {
                    introspect.get_sink_input_info(index, callback);
                } else {
                    introspect.get_sink_input_info_list(callback);
                }
            }
        }
        self.mainloop.unlock();
    }
    pub fn volume(&mut self, kind: Kind, index: u32, volume: ChannelVolumes) {
        let event = self.notify.clone();
        let callback =
            Some(Box::new(move |ok| event.push(Event::Applied(ok))) as Box<dyn FnMut(bool)>);
        self.mainloop.lock();
        let mut introspect = self.context.introspect();
        match kind {
            Kind::Output => {
                introspect.set_sink_volume_by_index(index, &volume, callback);
            }
            Kind::Input => {
                introspect.set_source_volume_by_index(index, &volume, callback);
            }
            Kind::Application => {
                introspect.set_sink_input_volume(index, &volume, callback);
            }
        }
        self.mainloop.unlock();
    }
    pub fn mute(&mut self, kind: Kind, index: u32, muted: bool) {
        let event = self.notify.clone();
        let callback =
            Some(Box::new(move |ok| event.push(Event::Applied(ok))) as Box<dyn FnMut(bool)>);
        self.mainloop.lock();
        let mut introspect = self.context.introspect();
        match kind {
            Kind::Output => {
                introspect.set_sink_mute_by_index(index, muted, callback);
            }
            Kind::Input => {
                introspect.set_source_mute_by_index(index, muted, callback);
            }
            Kind::Application => {
                introspect.set_sink_input_mute(index, muted, callback);
            }
        }
        self.mainloop.unlock();
    }
}
impl Drop for Pulse {
    fn drop(&mut self) {
        self.mainloop.lock();
        self.context.set_state_callback(None);
        self.context.set_subscribe_callback(None);
        self.context.disconnect();
        self.mainloop.unlock();
        self.mainloop.stop();
    }
}
pub(super) fn changed_kind(facility: Facility) -> Option<Kind> {
    match facility {
        Facility::Sink => Some(Kind::Output),
        Facility::Source => Some(Kind::Input),
        Facility::SinkInput => Some(Kind::Application),
        _ => None,
    }
}
pub(super) fn removed(operation: Operation) -> bool {
    operation == Operation::Removed
}
