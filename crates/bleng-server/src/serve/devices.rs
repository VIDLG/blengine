//! Inventory keys are local; platform identities require a cancellable host lookup.

use super::*;
use bleng_core::DeviceQueryKind;

impl SessionContext<'_> {
    pub(super) async fn devices(
        &self,
        kind: DeviceQueryKind,
        services: &[String],
    ) -> Result<ServerFrame, RequestError> {
        let uuids = canonical_uuids(services)?;
        let devices = self
            .wait(self.daemon.bleng.begin_query_devices(kind, uuids))
            .await?;
        Ok(ServerFrame::Devices { kind, devices })
    }

    pub(super) fn adopt_key(key: String) -> Result<ServerFrame, String> {
        parse_id("key", &key)?;
        Ok(ServerFrame::PeripheralAdopted {
            peripheral: key,
            source: AdoptSource::Key,
        })
    }

    pub(super) async fn adopt_platform(
        &self,
        platform_id: String,
    ) -> Result<ServerFrame, RequestError> {
        if platform_id.trim().is_empty() {
            return Err(RequestError::Input("the platform identity is empty".into()));
        }
        let id = self
            .wait(self.daemon.bleng.begin_adopt_platform(platform_id))
            .await?;
        Ok(ServerFrame::PeripheralAdopted {
            peripheral: id.value.to_string(),
            source: AdoptSource::Platform,
        })
    }
}
