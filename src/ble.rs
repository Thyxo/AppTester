//! Pc'en som Bluetooth-touchskærm, mus og tastatur (HID over GATT).
//! Opbygningen følger IceScreen Touch (MIT) og iMirror (GPL-3.0).

use crate::hid::{self, Report};
use crate::input::{BleState, Shared, Sink};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use windows::{
    Devices::Bluetooth::{
        BluetoothAdapter, BluetoothError, BluetoothLEDevice, BluetoothLEPreferredConnectionParameters,
        BluetoothLEPreferredConnectionParametersRequest, GenericAttributeProfile::*,
    },
    Foundation::TypedEventHandler,
    Security::Cryptography::CryptographicBuffer,
    Storage::Streams::IBuffer,
    core::{GUID, IInspectable, Result as WinResult},
};
use windows_future::{AsyncOperationCompletedHandler, AsyncStatus};

fn uuid(id: u16) -> GUID {
    GUID::from_u128(((id as u128) << 96) | 0x0000_1000_8000_0080_5f9b_34fb)
}
fn buffer(bytes: &[u8]) -> WinResult<IBuffer> {
    CryptographicBuffer::CreateFromByteArray(bytes)
}

type Values = Arc<Mutex<HashMap<u8, Vec<u8>>>>;

struct Peer {
    id: String,
    paired: bool,
    tried: Instant,
    // Holdes i live, så længe telefonen er forbundet: giver kort forsinkelse (ca. 15 ms i stedet for 45).
    _device: Option<BluetoothLEDevice>,
    _request: Option<BluetoothLEPreferredConnectionParametersRequest>,
}

pub struct Ble {
    providers: Vec<GattServiceProvider>,
    reports: HashMap<u8, GattLocalCharacteristic>,
    values: Values,
    peers: Vec<Peer>,
    target: Option<String>,
    shared: Arc<Shared>,
}

fn dansk(error: BluetoothError) -> String {
    match error {
        BluetoothError::RadioNotAvailable => "Bluetooth er slået fra på pc'en".into(),
        BluetoothError::ResourceInUse => "Et andet program bruger Bluetooth-styringen (luk AirMirror)".into(),
        BluetoothError::DisabledByPolicy | BluetoothError::DisabledByUser => "Windows blokerer for Bluetooth".into(),
        BluetoothError::NotSupported => "Pc'ens Bluetooth kan ikke bruges som mus".into(),
        other => format!("Bluetooth-fejl {}", other.0),
    }
}
fn win(error: windows::core::Error) -> String {
    format!("Bluetooth-fejl: {}", error.message())
}

impl Ble {
    pub fn start(shared: Arc<Shared>, keyboard: bool) -> Result<Self, String> {
        let adapter = BluetoothAdapter::GetDefaultAsync()
            .and_then(|op| op.get())
            .map_err(|_| "Bluetooth er slået fra på pc'en".to_string())?;
        if !adapter.IsPeripheralRoleSupported().map_err(win)? {
            return Err("Pc'ens Bluetooth kan ikke bruges som mus".into());
        }
        let values: Values = Arc::default();
        let mut ble =
            Self { providers: vec![], reports: HashMap::new(), values, peers: vec![], target: None, shared };
        // Batteri er pænt at have, men ikke nødvendigt.
        if let Ok(battery) = ble.provider(0x180F) {
            let _ = ble.fixed(&battery, 0x2A19, &[100], false);
        }
        let service = ble.provider(0x1812)?;
        ble.fixed(&service, 0x2A4A, &hid::HID_INFORMATION, true)?;
        ble.fixed(&service, 0x2A4B, &hid::report_map(keyboard), true)?;
        ble.control(&service, 0x2A4C, false)?;
        ble.control(&service, 0x2A4E, true)?;
        let mut ids = vec![hid::ID_MOUSE, hid::ID_TOUCH, hid::ID_CONSUMER];
        if keyboard {
            ids.push(hid::ID_KEYBOARD);
        }
        for id in ids {
            ble.report(&service, id)?;
        }
        for provider in &ble.providers {
            (|| {
                let p = GattServiceProviderAdvertisingParameters::new()?;
                p.SetIsConnectable(true)?;
                p.SetIsDiscoverable(true)?;
                provider.StartAdvertisingWithParameters(&p)
            })()
            .map_err(win)?;
        }
        Ok(ble)
    }

    fn provider(&mut self, id: u16) -> Result<GattLocalService, String> {
        let result = GattServiceProvider::CreateAsync(uuid(id)).and_then(|op| op.get()).map_err(win)?;
        match result.Error().map_err(win)? {
            BluetoothError::Success => {
                let provider = result.ServiceProvider().map_err(win)?;
                let service = provider.Service().map_err(win)?;
                self.providers.push(provider);
                Ok(service)
            }
            error => Err(dansk(error)),
        }
    }

    fn characteristic(
        service: &GattLocalService,
        id: u16,
        properties: GattCharacteristicProperties,
        encrypted: bool,
        value: Option<&[u8]>,
    ) -> Result<GattLocalCharacteristic, String> {
        let result = (|| {
            let p = GattLocalCharacteristicParameters::new()?;
            p.SetCharacteristicProperties(properties)?;
            if encrypted {
                // Kun en parret (krypteret) telefon må læse og tilmelde sig.
                p.SetReadProtectionLevel(GattProtectionLevel::EncryptionRequired)?;
                p.SetWriteProtectionLevel(GattProtectionLevel::EncryptionRequired)?;
            }
            if let Some(value) = value {
                p.SetStaticValue(&buffer(value)?)?;
            }
            service.CreateCharacteristicAsync(uuid(id), &p)?.get()
        })()
        .map_err(win)?;
        match result.Error().map_err(win)? {
            BluetoothError::Success => result.Characteristic().map_err(win),
            error => Err(dansk(error)),
        }
    }

    fn fixed(&self, service: &GattLocalService, id: u16, value: &[u8], encrypted: bool) -> Result<(), String> {
        Self::characteristic(service, id, GattCharacteristicProperties::Read, encrypted, Some(value)).map(drop)
    }

    /// Control Point (0x2A4C) og Protocol Mode (0x2A4E): telefonen skriver, vi husker blot værdien.
    fn control(&self, service: &GattLocalService, id: u16, readable: bool) -> Result<(), String> {
        let mut props = GattCharacteristicProperties::WriteWithoutResponse;
        if readable {
            props |= GattCharacteristicProperties::Read;
        }
        let ch = Self::characteristic(service, id, props, true, None)?;
        let value = Arc::new(AtomicU8::new(1));
        let written = value.clone();
        ch.WriteRequested(&TypedEventHandler::<GattLocalCharacteristic, GattWriteRequestedEventArgs>::new(move |_, args| {
            let Some(args) = args.as_ref() else { return Ok(()) };
            let deferral = args.GetDeferral()?;
            let done = (|| {
                let request = args.GetRequestAsync()?.get()?;
                let mut bytes = windows::core::Array::<u8>::new();
                CryptographicBuffer::CopyToByteArray(&request.Value()?, &mut bytes)?;
                if let Some(v) = bytes.first() {
                    written.store(*v, Ordering::Relaxed);
                }
                if request.Option()? == GattWriteOption::WriteWithResponse {
                    request.Respond()?;
                }
                Ok(())
            })();
            deferral.Complete()?;
            done
        }))
        .map_err(win)?;
        if readable {
            Self::on_read(&ch, "protokol", move || vec![value.load(Ordering::Relaxed)])?;
        }
        Ok(())
    }

    fn on_read(ch: &GattLocalCharacteristic, what: &'static str, value: impl Fn() -> Vec<u8> + Send + 'static) -> Result<(), String> {
        ch.ReadRequested(&TypedEventHandler::<GattLocalCharacteristic, GattReadRequestedEventArgs>::new(move |_, args| {
            let Some(args) = args.as_ref() else { return Ok(()) };
            let deferral = args.GetDeferral()?;
            crate::log!("telefonen læste: {what}");
            let done = (|| args.GetRequestAsync()?.get()?.RespondWithValue(&buffer(&value())?))();
            deferral.Complete()?;
            done
        }))
        .map(drop)
        .map_err(win)
    }

    fn report(&mut self, service: &GattLocalService, id: u8) -> Result<(), String> {
        let ch = Self::characteristic(
            service,
            0x2A4D,
            GattCharacteristicProperties::Read | GattCharacteristicProperties::Notify,
            true,
            None,
        )?;
        let empty = match id {
            hid::ID_MOUSE => vec![0; 4],
            hid::ID_TOUCH => vec![0; 13],
            hid::ID_CONSUMER => vec![0; 2],
            _ => vec![0; 8],
        };
        self.values.lock().unwrap().insert(id, empty.clone());
        // En læsning svarer altid med "intet holdt nede", så ingen kan læse, hvad der bliver skrevet.
        Self::on_read(&ch, "rapport", move || empty.clone())?;
        let shared = self.shared.clone();
        ch.SubscribedClientsChanged(&TypedEventHandler::<GattLocalCharacteristic, IInspectable>::new(move |_, _| {
            shared.wake();
            Ok(())
        }))
        .map_err(win)?;
        let result = (|| {
            let p = GattLocalDescriptorParameters::new()?;
            p.SetReadProtectionLevel(GattProtectionLevel::EncryptionRequired)?;
            p.SetStaticValue(&buffer(&[id, 1])?)?;
            ch.CreateDescriptorAsync(uuid(0x2908), &p)?.get()?.Error()
        })()
        .map_err(win)?;
        if result != BluetoothError::Success {
            return Err(dansk(result));
        }
        self.reports.insert(id, ch);
        Ok(())
    }

    fn active(ch: &GattLocalCharacteristic) -> WinResult<Vec<(String, GattSubscribedClient)>> {
        let mut out = vec![];
        for client in ch.SubscribedClients()? {
            let session = client.Session()?;
            if session.SessionStatus()? == GattSessionStatus::Active {
                out.push((session.DeviceId()?.Id()?.to_string(), client));
            }
        }
        Ok(out)
    }

    fn look_up(id: &str) -> Peer {
        let device = BluetoothLEDevice::FromIdAsync(&id.into()).and_then(|op| op.get()).ok();
        let paired = device
            .as_ref()
            .and_then(|d| d.DeviceInformation().ok()?.Pairing().ok()?.IsPaired().ok())
            .unwrap_or(false);
        let request = device.as_ref().filter(|_| paired).and_then(|d| {
            let wanted = BluetoothLEPreferredConnectionParameters::ThroughputOptimized().ok()?;
            d.RequestPreferredConnectionParameters(&wanted).ok()
        });
        Peer { id: id.into(), paired, tried: Instant::now(), _device: device, _request: request }
    }

    fn notify(ch: &GattLocalCharacteristic, client: &GattSubscribedClient, bytes: &[u8]) -> Result<(), String> {
        let op = ch.NotifyValueForSubscribedClientAsync(&buffer(bytes).map_err(win)?, client).map_err(win)?;
        let (tx, rx) = mpsc::channel();
        op.SetCompleted(&AsyncOperationCompletedHandler::<GattClientNotificationResult>::new(move |_, _| {
            let _ = tx.send(());
            Ok(())
        }))
        .map_err(win)?;
        // En telefon, der lige er gået uden for rækkevidde, må ikke låse styringen.
        let _ = rx.recv_timeout(Duration::from_millis(250));
        if op.Status().map_err(win)? != AsyncStatus::Completed {
            let _ = op.Cancel();
            return Err("Telefonen svarer ikke over Bluetooth".into());
        }
        match op.GetResults().and_then(|r| r.Status()).map_err(win)? {
            GattCommunicationStatus::Success => Ok(()),
            _ => Err("Telefonen svarer ikke over Bluetooth".into()),
        }
    }
}

impl Sink for Ble {
    fn ready(&self) -> bool {
        self.target.is_some()
    }

    fn send(&mut self, report: &Report) -> Result<(), String> {
        let target = self.target.as_ref().ok_or("iPhonen er ikke forbundet over Bluetooth")?;
        let ch = self.reports.get(&report.id()).ok_or("Tastaturet er slået fra i indstillingerne")?;
        let clients = Self::active(ch).map_err(win)?;
        let (_, client) = clients
            .iter()
            .find(|(id, _)| id == target)
            .ok_or("iPhonen er ikke forbundet over Bluetooth")?;
        Self::notify(ch, client, report.bytes())
    }

    /// Finder den parrede telefon, der sidst tilmeldte sig touch-rapporten.
    fn poll(&mut self) {
        let Some(touch) = self.reports.get(&hid::ID_TOUCH) else { return };
        let ids: Vec<String> = Self::active(touch).unwrap_or_default().into_iter().map(|(id, _)| id).collect();
        self.peers.retain(|p| ids.contains(&p.id));
        for id in &ids {
            match self.peers.iter().position(|p| &p.id == id) {
                Some(i) if !self.peers[i].paired && self.peers[i].tried.elapsed() > Duration::from_secs(2) => {
                    self.peers[i] = Self::look_up(id);
                }
                Some(_) => {}
                None => self.peers.push(Self::look_up(id)),
            }
        }
        let target = self.peers.iter().rev().find(|p| p.paired);
        self.target = target.map(|p| p.id.clone());
        let advertising = self
            .providers
            .last()
            .and_then(|p| p.AdvertisementStatus().ok())
            .is_some_and(|s| s == GattServiceProviderAdvertisementStatus::Started);
        self.shared.set_ble(match target {
            Some(p) => {
                let name = p._device.as_ref().and_then(|d| d.Name().ok()).map(|n| n.to_string()).unwrap_or_default();
                BleState::Connected(if name.is_empty() { "iPhone".into() } else { name })
            }
            None if !ids.is_empty() => BleState::Pairing,
            None if advertising => BleState::Waiting,
            None => BleState::Starting,
        });
    }
}

impl Drop for Ble {
    fn drop(&mut self) {
        for provider in &self.providers {
            let _ = provider.StopAdvertising();
        }
    }
}
