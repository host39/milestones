use rsauth::{EncryptionConfig, Sealer, testing::Fakes};

pub fn sealer() -> Sealer {
    let encryption = EncryptionConfig::new(Fakes::ENCRYPTION_KEY).expect("fixture key");
    rsauth::sealer(&encryption, "milestones")
}
