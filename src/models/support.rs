use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OfflinePolicy {
    #[default]
    FailClosed,
    UseCacheOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UnsupportedPlatformPolicy {
    #[default]
    Fail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UnavailableIsolationPolicy {
    #[default]
    FailClosed,
}

#[cfg(test)]
mod tests {
    use super::{OfflinePolicy, UnavailableIsolationPolicy, UnsupportedPlatformPolicy};

    #[test]
    fn support_policies_default_to_fail_closed() {
        assert_eq!(OfflinePolicy::default(), OfflinePolicy::FailClosed);
        assert_eq!(
            UnsupportedPlatformPolicy::default(),
            UnsupportedPlatformPolicy::Fail
        );
        assert_eq!(
            UnavailableIsolationPolicy::default(),
            UnavailableIsolationPolicy::FailClosed
        );
    }
}
