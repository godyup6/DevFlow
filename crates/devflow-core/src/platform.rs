use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(try_from = "String")]
pub enum Platform {
    Android,
    Ios,
    Ohos,
    Custom(String),
}

impl Platform {
    pub fn name(&self) -> &str {
        match self {
            Self::Android => "android",
            Self::Ios => "ios",
            Self::Ohos => "ohos",
            Self::Custom(id) => id,
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Android => "Android",
            Self::Ios => "iOS",
            Self::Ohos => "鸿蒙",
            Self::Custom(id) => id,
        }
    }

    pub fn index_in(&self, platforms: &[Self]) -> Result<usize> {
        platforms
            .iter()
            .position(|p| p == self)
            .ok_or_else(|| Error::invalid(format!("工作流未配置开发目标「{}」", self.name())))
    }
}

impl std::str::FromStr for Platform {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        match s {
            "android" => Ok(Self::Android),
            "ios" => Ok(Self::Ios),
            "ohos" => Ok(Self::Ohos),
            "shared" => Err(Error::invalid("shared 仅用于公共工程")),
            id if id.len() <= 64
                && id.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && id.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_')
                }) =>
            {
                Ok(Self::Custom(id.into()))
            }
            _ => Err(Error::invalid(
                "开发目标 ID 需以小写字母开头，仅支持小写字母、数字、短横线和下划线，最长 64 字符",
            )),
        }
    }
}

impl TryFrom<String> for Platform {
    type Error = Error;
    fn try_from(value: String) -> Result<Self> {
        value.parse()
    }
}

impl Serialize for Platform {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

pub(crate) fn remap_roles(old: &[Platform], roles: &[String], new: &[Platform]) -> Vec<String> {
    new.iter()
        .map(|target| {
            old.iter()
                .position(|p| p == target)
                .map(|index| roles[index].clone())
                .unwrap_or_else(|| "开发".into())
        })
        .collect()
}

pub(crate) fn legacy() -> Vec<Platform> {
    vec![Platform::Android, Platform::Ios, Platform::Ohos]
}

pub(crate) fn validate(platforms: &[Platform], roles: &[String]) -> Result<()> {
    for target in platforms {
        if let Platform::Custom(id) = target
            && id.parse::<Platform>()? != *target
        {
            return Err(Error::invalid("内置开发目标必须使用对应的平台标识"));
        }
    }
    if platforms.len() != roles.len()
        || platforms.iter().collect::<HashSet<_>>().len() != platforms.len()
        || !roles.iter().any(|r| r == "开发")
        || roles
            .iter()
            .any(|r| !matches!(r.as_str(), "开发" | "仅参考" | "跳过"))
    {
        return Err(Error::invalid(
            "开发目标须唯一且与角色一一对应，并至少保留一个开发目标",
        ));
    }
    Ok(())
}
