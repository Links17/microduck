//! Find official Microducks without pairing or opening a robot session.
use btleplug::{
    api::{Central, CentralState, Manager as _, Peripheral as _, ScanFilter},
    platform::Manager,
};
use serde::Serialize;
use std::time::Duration;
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
pub async fn scan() -> Result<Vec<NearbyRobot>> {
    tokio::time::timeout(Duration::from_secs(16), scan_radio())
        .await
        .map_err(|_| radio_error("Bluetooth unavailable or permission pending"))?
}
async fn scan_radio() -> Result<Vec<NearbyRobot>> {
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
    tokio::time::sleep(Duration::from_secs(8)).await;
    let devices = adapter.peripherals().await;
    adapter.stop_scan().await.map_err(radio_error)?;
    let mut robots = Vec::new();
    for device in devices.map_err(radio_error)? {
        let Some(p) = device.properties().await.map_err(radio_error)? else {
            continue;
        };
        if p.services.contains(&btd::gatt::SERVICE_UUID) {
            let address = btd::adv::address_in(&p.manufacturer_data).map(|ip| ip.to_string());
            robots.push(NearbyRobot {
                name: p.local_name.unwrap_or_else(|| device.id().to_string()),
                needs_wifi: address.is_none() && btd::adv::has_address_field(&p.manufacturer_data),
                address,
            });
        }
    }
    robots.sort_by(|a, b| a.name.cmp(&b.name).then(a.address.cmp(&b.address)));
    Ok(robots)
}
