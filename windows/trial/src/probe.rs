//! Finds out why Windows refuses to announce this PC: which announcements it takes, and what else
//! may be using Bluetooth.

use std::process::Command;
use std::thread::sleep;
use std::time::Duration;
use windows::core::{Result, GUID};
use windows::Devices::Bluetooth::Advertisement::{
    BluetoothLEAdvertisementPublisher, BluetoothLEAdvertisementPublisherStatusChangedEventArgs, BluetoothLEManufacturerData,
};
use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattCharacteristicProperties, GattLocalCharacteristicParameters, GattServiceProvider,
    GattServiceProviderAdvertisementStatusChangedEventArgs, GattServiceProviderAdvertisingParameters,
};
use windows::Devices::Bluetooth::{BluetoothAdapter, BluetoothConnectionStatus, BluetoothLEDevice};
use windows::Devices::Enumeration::DeviceInformation;
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::{DataWriter, IBuffer};

const BASE: u128 = 0x0000_0000_0000_1000_8000_0080_5f9b_34fb;
const QUICK_SHARE: u128 = BASE | 0xFEF3 << 96;
const TERRALINK: u128 = BASE | 0x4460 << 96;
const UNKNOWN: u128 = 0x7d1c_5a0e_93b4_4f27_a6d8_2be1_60c3_f95a;

pub fn run(log: fn(String)) {
    println!("Testing which announcements Windows takes. This takes about 20 seconds.");
    for (what, result) in [("adapter", adapter()), ("connected Bluetooth LE devices", connected())] {
        log(format!("{what}: {}", result.unwrap_or_else(|e| e.to_string())));
    }
    // Programs that are known to announce.
    let words = ["terralink", "nearby", "quick", "share", "phone"];
    let list = output("tasklist", &["/fo", "csv", "/nh"]).to_lowercase();
    let names: Vec<&str> = list.lines().filter_map(|l| l.split('"').nth(1)).filter(|n| words.iter().any(|w| n.contains(w))).collect();
    log(format!("programs: {names:?}"));
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\CDP";
    let setting = output("reg", &["query", key, "/v", "NearShareChannelUserAuthzPolicy"]);
    log(format!("Windows' nearby sharing (0 is off): {:?}", setting.split_whitespace().last()));

    for (what, id, data, connectable) in [
        ("Quick Share, no data", QUICK_SHARE, 0, true),
        ("Quick Share, 15 bytes", QUICK_SHARE, 15, true),
        ("Quick Share, 17 bytes", QUICK_SHARE, 17, true),
        ("Quick Share, 20 bytes", QUICK_SHARE, 20, true),
        ("Quick Share, 23 bytes", QUICK_SHARE, 23, true),
        ("TerraLink, 13 bytes", TERRALINK, 13, true),
    ] {
        let result = service(id, data, connectable, log).unwrap_or_else(|e| format!("error {e}"));
        log(format!("test, {what}: {result}"));
        sleep(Duration::from_secs(1));
    }
    log(format!("test, plain announcement: {}", plain(log).unwrap_or_else(|e| format!("error {e}"))));
}

fn output(program: &str, args: &[&str]) -> String {
    let out = Command::new(program).args(args).output();
    out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

fn buffer(len: usize) -> Result<IBuffer> {
    let w = DataWriter::new()?;
    w.WriteBytes(&vec![b'A'; len])?;
    w.DetachBuffer()
}

fn adapter() -> Result<String> {
    let a = BluetoothAdapter::GetDefaultAsync()?.get()?;
    Ok(format!(
        "peripheral {}, offload {}, extended {}, longest announcement {}",
        a.IsPeripheralRoleSupported()?,
        a.IsAdvertisementOffloadSupported()?,
        a.IsExtendedAdvertisingSupported()?,
        a.MaxAdvertisementDataLength()?
    ))
}

fn connected() -> Result<String> {
    let which = BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(BluetoothConnectionStatus::Connected)?;
    Ok(DeviceInformation::FindAllAsyncAqsFilter(&which)?.get()?.Size()?.to_string())
}

fn service(id: u128, data: usize, connectable: bool, log: fn(String)) -> Result<String> {
    let made = GattServiceProvider::CreateAsync(GUID::from_u128(id))?.get()?;
    let provider = match made.ServiceProvider() {
        Ok(p) => p,
        Err(_) => return Ok(format!("no service, {:?}", made.Error()?)),
    };
    let c = GattLocalCharacteristicParameters::new()?;
    c.SetCharacteristicProperties(GattCharacteristicProperties::Read)?;
    c.SetStaticValue(&buffer(1)?)?;
    provider.Service()?.CreateCharacteristicAsync(GUID::from_u128(UNKNOWN + 1), &c)?.get()?;
    let p = GattServiceProviderAdvertisingParameters::new()?;
    p.SetIsDiscoverable(connectable)?;
    p.SetIsConnectable(connectable)?;
    if data > 0 {
        p.SetServiceData(&buffer(data)?)?;
    }
    provider.AdvertisementStatusChanged(
        &TypedEventHandler::<_, GattServiceProviderAdvertisementStatusChangedEventArgs>::new(move |_, a| {
            if let Some(a) = a.as_ref() {
                log(format!("  status {:?}, {:?}", a.Status()?, a.Error()?));
            }
            Ok(())
        }),
    )?;
    provider.StartAdvertisingWithParameters(&p)?;
    sleep(Duration::from_secs(2));
    let status = provider.AdvertisementStatus()?;
    let _ = provider.StopAdvertising();
    Ok(format!("{status:?}"))
}

fn plain(log: fn(String)) -> Result<String> {
    let p = BluetoothLEAdvertisementPublisher::new()?;
    p.Advertisement()?.ManufacturerData()?.Append(&BluetoothLEManufacturerData::Create(0xFFFF, &buffer(4)?)?)?;
    p.StatusChanged(&TypedEventHandler::<_, BluetoothLEAdvertisementPublisherStatusChangedEventArgs>::new(move |_, a| {
        if let Some(a) = a.as_ref() {
            log(format!("plain announcement: {:?}, {:?}", a.Status()?, a.Error()?));
        }
        Ok(())
    }))?;
    p.Start()?;
    sleep(Duration::from_secs(2));
    let status = p.Status()?;
    let _ = p.Stop();
    Ok(format!("{status:?}"))
}
