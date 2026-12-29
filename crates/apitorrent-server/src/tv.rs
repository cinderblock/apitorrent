//! The media server for TVs ([`apitorrent_tv`]), with the media this server shows.

use apitorrent_text::Text;

use apitorrent_core::Core;
use apitorrent_core::content::ContentError;
use apitorrent_core::in_use::InUse;
use apitorrent_core::media::{Cover, MediaError, View};
use apitorrent_media::Everything;
use apitorrent_tv::Library;
use apitorrent_types::media::{TvSettings, TvStatus};

pub use apitorrent_tv::Leaving;

use crate::content_routes::{Access, Source};

/// Run the media server for TVs as the settings say, until `shutdown` resolves.
pub async fn serve_tvs(core: Core, shutdown: impl Future<Output = Leaving> + Send) {
    apitorrent_tv::serve_tvs(Shown(core), shutdown).await;
}

#[derive(Clone)]
struct Shown(Core);

impl Library for Shown {
    type Own = Core;
    type File = Source;
    type Grant = Access;

    async fn device(&self) -> Result<String, Text> {
        let identity = self.0.media_identity().await;
        identity.map(|i| i.device).map_err(|e| e.text())
    }

    fn settings(&self) -> TvSettings {
        self.0.settings().media.tvs
    }

    async fn changed(&self) {
        self.0.media_changed().await;
    }

    fn set_status(&self, status: TvStatus) {
        self.0.set_tv_status(status);
    }

    fn in_use(&self) -> &InUse {
        self.0.sending()
    }

    async fn version(&self) -> u32 {
        self.0.media_version().await
    }

    async fn everything(&self) -> Everything<'_, Core> {
        self.0.everything().await
    }

    async fn cover(&self, id: &str, name: &str, small: bool) -> Result<Cover, MediaError> {
        self.0.tv_cover(id, name, small).await
    }

    async fn open(&self, id: &str) -> Result<(Source, Access), ContentError> {
        let place = self.0.media_file(View::All, id).await;
        let place = place.map_err(|_| ContentError::NotFound)?;
        let file = self.0.open_media(&place).await?;
        Ok((Source::Media(file), Access::tv(&self.0, id)))
    }
}
