//! USB device handling for Maschine MK1.
//!
//! This module handles device discovery, kernel driver management, and endpoint setup.

use anyhow::{Context, Result};
use nusb::{
    ErrorKind, MaybeFuture,
    io::{EndpointRead, EndpointWrite},
    list_devices,
    transfer::{Bulk, In, Out},
};
use std::time::Duration;

pub const MASCHINE_MK1_VID: u16 = 0x17cc;
pub const MASCHINE_MK1_PID: u16 = 0x0808;

/// Guard that re-attaches a kernel driver on drop if we detached it to claim the interface.
pub struct KernelDriverGuard<'a> {
    device: &'a nusb::Device,
    interface_number: u8,
    did_detach: bool,
}

impl<'a> KernelDriverGuard<'a> {
    pub fn new(device: &'a nusb::Device, interface_number: u8) -> Self {
        Self {
            device,
            interface_number,
            did_detach: false,
        }
    }

    /// Detach the kernel driver if the interface is busy. Call this before set_configuration.
    pub fn detach_if_busy(&mut self) -> Result<()> {
        #[cfg(target_os = "linux")]
        {
            match self.device.detach_kernel_driver(self.interface_number) {
                Ok(()) => {
                    eprintln!(
                        "Detached kernel driver from interface {}",
                        self.interface_number
                    );
                    self.did_detach = true;
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    // No kernel driver attached, that's fine
                }
                Err(_) => {
                    // Other errors - might not be a kernel driver issue
                    // Swallow and let the subsequent operations try
                }
            }
        }
        Ok(())
    }

    /// Claim the interface after detaching kernel driver if needed.
    pub fn claim(&mut self) -> Result<nusb::Interface> {
        self.device
            .claim_interface(self.interface_number)
            .wait()
            .context("failed to claim interface")
    }
}

impl<'a> Drop for KernelDriverGuard<'a> {
    fn drop(&mut self) {
        if self.did_detach {
            eprintln!(
                "Re-attaching kernel driver to interface {}...",
                self.interface_number
            );
            if let Err(e) = self.device.attach_kernel_driver(self.interface_number) {
                eprintln!("Warning: failed to re-attach kernel driver: {:?}", e);
            }
        }
    }
}

/// Discovered USB endpoints for the Maschine MK1.
pub struct MaschineEndpoints {
    pub control_writer: EndpointWrite<Bulk>,
    pub display_writer: EndpointWrite<Bulk>,
    pub buttons_and_dials_reader: EndpointRead<Bulk>,
    pub pads_reader: EndpointRead<Bulk>,
}

/// Control-endpoint write timeout.
///
/// Healthy bulk OUT transfers to this device complete in tens of microseconds;
/// the device does go busy for hundreds of milliseconds occasionally (LED
/// rendering, etc). nusb does **not** cancel a transfer that times out (see
/// `EndpointWrite::set_write_timeout` docs), and `flush()` submits unconditionally,
/// so too-tight a timeout leaves stale URBs in the controller queue: they pile up
/// under a periodic writer and wedge EP 0x01 OUT for minutes. 500 ms is a ~1000x
/// margin over healthy writes while still flagging a genuinely wedged endpoint.
/// Override with `MASCHINE_WRITE_TIMEOUT_MS`.
fn write_timeout_ms() -> u64 {
    std::env::var("MASCHINE_WRITE_TIMEOUT_MS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(500)
}

/// Find and open the Maschine MK1 device.
pub fn find_and_open_device() -> Result<nusb::Device> {
    let device_info = list_devices()
        .wait()?
        .find(|dev| dev.vendor_id() == MASCHINE_MK1_VID && dev.product_id() == MASCHINE_MK1_PID)
        .context("failed to find device")?;

    println!("device_info: {:?}", device_info);
    println!();

    let device = device_info.open().wait().context("failed to open device")?;

    for configuration in device.configurations() {
        println!("{:?}", configuration);
        println!();
    }

    Ok(device)
}

/// Set up the device configuration and claim the interface.
pub fn setup_device(device: &nusb::Device) -> Result<MaschineEndpoints> {
    let mut kernel_guard = KernelDriverGuard::new(device, 0);

    // Detach kernel driver before changing configuration (needed on Linux)
    kernel_guard.detach_if_busy()?;

    device
        .set_configuration(1)
        .wait()
        .context("failed to set configuration")?;

    let claimed_interface = kernel_guard.claim()?;

    claimed_interface
        .set_alt_setting(1)
        .wait()
        .context("failed to set alt setting")?;

    let control_writer = claimed_interface
        .endpoint::<Bulk, Out>(0x01)
        .context("failed to get control writer")?
        .writer(512)
        .with_write_timeout(Duration::from_millis(write_timeout_ms()))
        .with_num_transfers(1);

    let display_writer = claimed_interface
        .endpoint::<Bulk, Out>(0x08)
        .context("failed to get display writer")?
        .writer(512)
        .with_write_timeout(Duration::from_millis(write_timeout_ms()))
        .with_num_transfers(1);

    let buttons_and_dials_reader = claimed_interface
        .endpoint::<Bulk, In>(0x81)
        .context("failed to get buttons and dials reader")?
        .reader(512)
        .with_read_timeout(Duration::from_millis(10))
        .with_num_transfers(1);

    let pads_reader = claimed_interface
        .endpoint::<Bulk, In>(0x84)
        .context("failed to get pads reader")?
        .reader(512)
        .with_read_timeout(Duration::from_millis(10))
        .with_num_transfers(1);

    Ok(MaschineEndpoints {
        control_writer,
        display_writer,
        buttons_and_dials_reader,
        pads_reader,
    })
}
