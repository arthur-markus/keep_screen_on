#[cfg(not(any(target_os = "windows", target_os = "linux")))]
compile_error!("This crate only supports Windows and Linux platforms.");

#[cfg(target_os = "windows")]
mod windows_impl;

#[cfg(target_os = "linux")]
mod linux_impl;

#[cfg_attr(target_os = "windows", derive(Default))]
pub struct KeepScreenOn {
    #[cfg(target_os = "linux")]
    keep_screen_on: linux_impl::KeepScreenOn,
}

#[cfg(target_os = "linux")]
impl Default for KeepScreenOn {
    fn default() -> Self {
        Self {
            keep_screen_on: linux_impl::KeepScreenOn::new(),
        }
    }
}

impl KeepScreenOn {
    pub fn enable(&mut self) -> Result<(), anyhow::Error> {
        #[cfg(target_os = "windows")]
        {
            if windows_impl::KeepScreenOn::keep_screen_on(true) {
                Ok(())
            } else {
                Err(anyhow::anyhow!("Enabling Failed"))
            }
        }

        #[cfg(target_os = "linux")]
        {
            self.keep_screen_on.keep_screen_on(true)?;

            Ok(())
        }
    }

    pub fn disable(&mut self) -> Result<(), anyhow::Error> {
        #[cfg(target_os = "windows")]
        {
            if windows_impl::KeepScreenOn::keep_screen_on(false) {
                Ok(())
            } else {
                Err(anyhow::anyhow!("Disabling Failed"))
            }
        }

        #[cfg(target_os = "linux")]
        {
            self.keep_screen_on.keep_screen_on(false)?;

            Ok(())
        }
    }
}
