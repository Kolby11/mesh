use super::component::{ComponentHarness, HarnessError};
use mesh_core_presentation::accessibility::AccessibilityPlatform;

impl ComponentHarness {
    /// Publish the mounted surface's accessibility tree through `platform`,
    /// as a running shell does through AT-SPI. Nothing is published until the
    /// platform reports that assistive technology is listening.
    pub fn publish_accessibility_to(&mut self, platform: Box<dyn AccessibilityPlatform>) {
        self.shell.set_accessibility_platform(Some(platform));
    }

    /// One loop turn of accessibility work: carry out what assistive
    /// technology asked for, settle, and publish what changed.
    pub fn accessibility_turn(&mut self) -> Result<(), HarnessError> {
        let mut requests = self.shell.dispatch_accessibility_events();
        self.shell.drain_requests(&mut requests)?;
        self.settle()?;
        self.shell.publish_accessibility();
        Ok(())
    }
}
