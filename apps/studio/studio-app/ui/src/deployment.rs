//! Six independent assignments against the robot's model console.
use crate::{
    api::{self, DeviceModel, ModelRecord, SessionFacts},
    copy::catalog,
    panel::Panel,
    viewer::{SlotText, candidates, glyph},
};
use leptos::{prelude::*, task::spawn_local};
use studio_core::{Locale, domain::ModelSlot};

#[derive(Clone)]
enum Pick {
    Official,
    Local(ModelRecord),
}
impl Pick {
    fn label(&self, l: Locale) -> String {
        match self {
            Self::Official => l.pick("官方最新固件", "Latest official firmware").into(),
            Self::Local(r) => r.name.clone(),
        }
    }
    fn id(&self) -> Option<String> {
        match self {
            Self::Official => None,
            Self::Local(r) => Some(r.id.clone()),
        }
    }
}
#[component]
pub fn DeploymentPanel(
    session: ReadSignal<Option<SessionFacts>>,
    locale: ReadSignal<Locale>,
    set_panel: WriteSignal<Panel>,
    open_connect: WriteSignal<bool>,
) -> impl IntoView {
    view! { {move || if session.get().is_some(){view!{<crate::deploy::DeployPanel session=session locale=locale/>}.into_any()}else{view!{<ConsoleDeployment locale=locale set_panel=set_panel open_connect=open_connect/>}.into_any()}} }
}

#[component]
fn ConsoleDeployment(
    locale: ReadSignal<Locale>,
    set_panel: WriteSignal<Panel>,
    open_connect: WriteSignal<bool>,
) -> impl IntoView {
    let host = RwSignal::new(String::new());
    let port = RwSignal::new("8090".to_owned());
    let endpoint = RwSignal::new(None::<(String, u16)>);
    let current = RwSignal::new(Vec::<DeviceModel>::new());
    let library = RwSignal::new(Vec::<ModelRecord>::new());
    let picks = RwSignal::new(vec![None::<Pick>; 6]);
    let menu = RwSignal::new(None::<usize>);
    let busy = RwSignal::new(false);
    let message = RwSignal::new(None::<String>);
    let history = RwSignal::new(Vec::<String>::new());
    let count = Memo::new(move |_| picks.get().iter().flatten().count());
    if let Some(record) = crate::panel::take_model() {
        if let Some(slot) = record.slot.or_else(|| {
            ModelSlot::ALL
                .into_iter()
                .find(|s| s.matches(record.task.as_deref().unwrap_or(&record.file)))
        }) {
            picks.update(|v| v[slot.index()] = Some(Pick::Local(record)));
        } else {
            message.set(Some(
                locale
                    .get()
                    .pick(
                        "请在模型库指定此模型的槽位。",
                        "Assign this model a slot in the library.",
                    )
                    .into(),
            ));
        }
    }
    spawn_local(async move {
        match api::models_list(None).await {
            Ok(list) => library.set(list),
            Err(e) => message.set(Some(e.coded())),
        }
    });
    let connect = move |_| {
        if endpoint.get().is_some() {
            endpoint.set(None);
            current.set(vec![]);
            message.set(None);
            return;
        }
        let address = host.get().trim().to_owned();
        let Some(number) = port
            .get()
            .parse::<u16>()
            .ok()
            .filter(|p| *p > 0 && !address.is_empty())
        else {
            message.set(Some(
                locale
                    .get()
                    .pick(
                        "请输入机器人地址和有效端口。",
                        "Enter a robot address and valid port.",
                    )
                    .into(),
            ));
            return;
        };
        busy.set(true);
        message.set(None);
        spawn_local(async move {
            match api::deployment_inspect(address.clone(), number).await {
                Ok(list) => {
                    current.set(list);
                    endpoint.set(Some((address, number)));
                }
                Err(e) => message.set(Some(e.coded())),
            };
            busy.set(false);
        });
    };
    let deploy = move |_| {
        let Some((address, port)) = endpoint.get() else {
            return;
        };
        let changes = picks.get();
        busy.set(true);
        message.set(None);
        menu.set(None);
        spawn_local(async move {
            for (slot, selection) in ModelSlot::ALL.into_iter().zip(changes) {
                let Some(pick) = selection else {
                    continue;
                };
                match api::deployment_apply(address.clone(), port, slot, pick.id()).await {
                    Ok(model) => {
                        history.update(|v| {
                            v.push(format!(
                                "{} · {} · SHA256 {}",
                                model.id, model.path, model.sha256
                            ))
                        });
                        current.update(|v| {
                            v.retain(|m| m.id != model.id);
                            v.push(model);
                        });
                    }
                    Err(e) => {
                        message.set(Some(e.coded()));
                        break;
                    }
                }
            }
            busy.set(false);
        });
    };
    let choose = move |idx, value| {
        picks.update(|v| v[idx] = value);
        menu.set(None);
        message.set(None);
    };
    view! {<section class="console-deploy">
    <header class="sim-head"><h1 class="sim-title">{move||locale.get().pick("部署模型","Deploy models")}</h1><button class="sim-manage" on:click=move |_|set_panel.set(Panel::Models)>{move||locale.get().pick("管理模型库","Manage model library")}</button></header>
    <div class="official-connect"><div><strong>"Microduck"</strong><small>{move||locale.get().pick("通过蓝牙查找，通过 Wi-Fi 连接","Discover via Bluetooth and connect over Wi-Fi")}</small></div><button class="primary" on:click=move |_|open_connect.set(true)>{move||locale.get().pick("连接我的 Microduck","Connect my Microduck")}</button></div>
    <details class="wonderduck-connection"><summary>{move||locale.get().pick("WonderDuck 控制台连接","WonderDuck console connection")}</summary><div class="deploy-address">
    <label class="field"><span>{move||locale.get().pick("机器人地址","Robot address")}</span><input placeholder=move||locale.get().pick("局域网 IP","LAN IP") disabled=move||busy.get()||endpoint.get().is_some() prop:value=move||host.get() on:input=move|e|host.set(event_target_value(&e))/></label>
    <label class="field"><span>{move||locale.get().pick("端口","Port")}</span><input disabled=move||busy.get()||endpoint.get().is_some() prop:value=move||port.get() on:input=move|e|port.set(event_target_value(&e))/></label>
    <span class="deploy-status" class:online=move||endpoint.get().is_some()>{move||if endpoint.get().is_some(){locale.get().pick("● 已连接","● Connected")}else{locale.get().pick("● 未连接","● Disconnected")}}</span>
    <button class:primary=move||endpoint.get().is_none() class:ghost=move||endpoint.get().is_some() disabled=move||busy.get() on:click=connect>{move||if endpoint.get().is_some(){locale.get().pick("断开连接","Disconnect")}else{locale.get().pick("连接机器人","Connect robot")}}</button></div></details>
    <div class="deploy-scroll"><div class="slot-grid">{ModelSlot::ALL.into_iter().map(|slot|{
        let i=slot.index();let key=slot.console_id();
        view!{<article class="slot-card"><div class="slot-top"><img class="slot-thumb" src=format!("deployment-art/{i}.png") alt=""/><div class="slot-copy">
        <span class="slot-badge">{move||{let t=catalog(locale.get()).simulate;if slot.basic(){t.slot_basic}else{t.slot_action}}}</span>
        <h3 class="slot-title">{move||slot.name(&catalog(locale.get()).simulate)}</h3><p class="slot-sub">{move||slot.hint(&catalog(locale.get()).simulate)}</p></div></div>
        <div class="slot-field"><button class="slot-select" class:picked=move||picks.get()[i].is_some() disabled=move||busy.get() aria-haspopup="listbox" aria-expanded=move||(menu.get()==Some(i)).to_string() on:click=move |_|menu.update(|v|*v=if *v==Some(i){None}else{Some(i)})>
        <span class="slot-select-label">{move||picks.get()[i].as_ref().map(|p|p.label(locale.get())).unwrap_or_else(||locale.get().pick("不更改（未选择）","No change (unselected)").into())}</span>
        {move||picks.get()[i].is_some().then(||view!{<span class="deploy-tag">{if matches!(picks.get()[i],Some(Pick::Official)){locale.get().pick("官方","Official")}else{locale.get().pick("本地","Local")}}</span>})}
        {glyph("M6 9l6 6 6-6")}</button>
            {move||picks.get()[i].is_some().then(||view!{<button class="deploy-unpick" aria-label=locale.get().pick("清空此槽位选择","Clear this slot selection") disabled=move||busy.get() on:click=move |_|choose(i,None)>"×"</button>})}
        {move||(menu.get()==Some(i)).then(||view!{<div class="menu-scrim" on:click=move |_|menu.set(None)></div><div class="slot-menu" role="listbox">
        <button class="slot-menu-item" on:click=move |_|choose(i,Some(Pick::Official))>{locale.get().pick("官方最新固件","Latest official firmware")}</button>
        <p class="slot-menu-label">{locale.get().pick("软件模型库","Software model library")}</p>
        {candidates(&library.get(),slot).is_empty().then(||view!{<p class="slot-menu-empty">{locale.get().pick("暂无对应槽位模型","No models for this slot")}</p>})}
            {candidates(&library.get(),slot).into_iter().map(|record|{let name=record.name.clone();let file=record.file.clone();view!{<button class="slot-menu-item" on:click=move |_|choose(i,Some(Pick::Local(record.clone())))><span>{name}<small>{file}</small></span></button>}}).collect_view()}
        <button class="slot-menu-item" on:click=move |_|choose(i,None)>{locale.get().pick("清空选择 · 不更改","Clear selection · No change")}</button></div>})}</div>
        <small class="deploy-current">{move||{let l=locale.get();let status=current.get().into_iter().find(|m|m.id==key).map(|m|m.path.rsplit('/').next().unwrap_or(&m.path).to_owned()).unwrap_or_else(||if endpoint.get().is_some(){l.pick("未加载","Not loaded")}else{l.pick("未获取","Not retrieved")}.into());format!("{}{}",l.pick("当前：","Current: "),status)}}</small></article>}
    }).collect_view()}</div>
    {move||(!history.get().is_empty()).then(||view!{<details><summary>{locale.get().pick("部署记录","Deployment log")}</summary>{history.get().into_iter().map(|entry|view!{<p>{entry}</p>}).collect_view()}</details>})}</div>
    {move||message.get().map(|m|view!{<p class="deploy-error" role="alert">{m}</p>})}
    <footer class="sim-footer"><p class="sim-count">{move||{let n=count.get();if locale.get().pick("zh","en")=="zh"{format!("已选择 {n} 个槽位，其余 {} 个保持不变",6-n)}else{format!("{n} slots selected, {} unchanged",6-n)}}}</p><div class="sim-actions"><button class="sim-manage" disabled=move||busy.get() on:click=move |_|{picks.set(vec![None;6]);menu.set(None);}>{move||locale.get().pick("清空选择","Clear selection")}</button><div class="deploy-submit">
    <button class="primary" disabled=move||busy.get()||count.get()==0||endpoint.get().is_none() on:click=deploy>{glyph("M12 3v12m-4-4 4 4 4-4M4 16v4h16v-4")}{move||locale.get().pick("部署所选模型","Deploy selected models")}</button>
    {move||endpoint.get().is_none().then(||view!{<small>{locale.get().pick("请先连接机器人。","Connect to the robot first.")}</small>})}</div></div></footer></section>}
}
