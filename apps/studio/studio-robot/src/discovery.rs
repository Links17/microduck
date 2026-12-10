//! Find official Microducks without pairing or opening a robot session.
use btleplug::platform::Adapter;
use btleplug::{
    api::{Central, CentralState, Manager as _, Peripheral as _, ScanFilter},
    platform::Manager,
};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use studio_core::{Error, ErrorCode, Result};
#[derive(Serialize)]
pub struct NearbyRobot {
    pub name: String,
    pub address: Option<String>,
    pub needs_wifi: bool,
}
fn radio_error(e: impl ToString) -> Error {
    Error::with_code(ErrorCode::TransportIo, e.to_string())
}
#[derive(Serialize)]
pub struct ScanReport {
    pub devices: usize,
    pub unnamed: usize,
    pub robots: Vec<NearbyRobot>,
}
pub async fn scan() -> Result<ScanReport> {
    tokio::time::timeout(Duration::from_secs(16), scan_radio())
        .await
        .map_err(|_| radio_error("Bluetooth unavailable or permission pending"))?
}
async fn scan_radio() -> Result<ScanReport> {
    let manager = Manager::new().await.map_err(radio_error)?;
    let adapter = manager
        .adapters()
        .await
        .map_err(radio_error)?
        .into_iter()
        .next()
        .ok_or_else(|| radio_error("Bluetooth adapter unavailable"))?;
    if adapter.adapter_state().await.map_err(radio_error)? == CentralState::PoweredOff {
        return Err(radio_error("Bluetooth is turned off"));
    }
    adapter
        .start_scan(ScanFilter::default())
        .await
        .map_err(radio_error)?;
    let result = collect(&adapter).await;
    adapter.stop_scan().await.map_err(radio_error)?;
    result
}

async fn collect(adapter: &Adapter) -> Result<ScanReport> {
    let mut seen = HashSet::new();
    let mut named = HashSet::new();
    let mut ducks = HashMap::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        for device in adapter.peripherals().await.map_err(radio_error)? {
            let id = device.id();
            seen.insert(id.clone());
            let Some(p) = device.properties().await.map_err(radio_error)? else {
                continue;
            };
            if p.local_name.is_some() {
                named.insert(id.clone());
            }
            if p.services.contains(&btd::gatt::SERVICE_UUID) || ducks.contains_key(&id) {
                let robot = ducks.entry(id.clone()).or_insert_with(|| NearbyRobot {
                    name: id.to_string(),
                    address: None,
                    needs_wifi: false,
                });
                if let Some(name) = p.local_name {
                    robot.name = name;
                }
                if btd::adv::has_address_field(&p.manufacturer_data) {
                    robot.address =
                        btd::adv::address_in(&p.manufacturer_data).map(|ip| ip.to_string());
                    robot.needs_wifi = robot.address.is_none();
                }
            }
        }
        if tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    let mut robots: Vec<_> = ducks.into_values().collect();
    robots.sort_by(|a, b| a.name.cmp(&b.name).then(a.address.cmp(&b.address)));
    Ok(ScanReport {
        devices: seen.len(),
        unnamed: seen.len() - named.len(),
        robots,
    })
}
