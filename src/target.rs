use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    AArch64,
    X86_64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    MacOs,
    Linux,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub arch: Arch,
    pub os: Os,
}

impl Target {
    pub const AARCH64_DARWIN: Target = Target {
        arch: Arch::AArch64,
        os: Os::MacOs,
    };
    pub const AARCH64_LINUX: Target = Target {
        arch: Arch::AArch64,
        os: Os::Linux,
    };
    pub const X86_64_DARWIN: Target = Target {
        arch: Arch::X86_64,
        os: Os::MacOs,
    };
    pub const X86_64_LINUX: Target = Target {
        arch: Arch::X86_64,
        os: Os::Linux,
    };

    pub const ALL: [Target; 4] = [
        Self::AARCH64_DARWIN,
        Self::AARCH64_LINUX,
        Self::X86_64_DARWIN,
        Self::X86_64_LINUX,
    ];

    pub fn host() -> Result<Self, String> {
        let arch = match std::env::consts::ARCH {
            "aarch64" => Arch::AArch64,
            "x86_64" => Arch::X86_64,
            other => return Err(format!("unsupported host architecture: {other}")),
        };
        let os = match std::env::consts::OS {
            "macos" => Os::MacOs,
            "linux" => Os::Linux,
            other => return Err(format!("unsupported host OS: {other}")),
        };
        Ok(Target { arch, os })
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "aarch64-apple-darwin" | "arm64-apple-darwin" | "arm64-macos" => {
                Ok(Self::AARCH64_DARWIN)
            }
            "aarch64-unknown-linux-gnu" | "aarch64-linux-gnu" | "arm64-linux" => {
                Ok(Self::AARCH64_LINUX)
            }
            "x86_64-apple-darwin" | "x86_64-macos" => Ok(Self::X86_64_DARWIN),
            "x86_64-unknown-linux-gnu" | "x86_64-linux-gnu" | "x86_64-linux" => {
                Ok(Self::X86_64_LINUX)
            }
            _ => Err(format!(
                "unknown target '{s}'; expected one of: aarch64-apple-darwin, aarch64-unknown-linux-gnu, x86_64-apple-darwin, x86_64-unknown-linux-gnu"
            )),
        }
    }

    pub fn triple(self) -> &'static str {
        match (self.arch, self.os) {
            (Arch::AArch64, Os::MacOs) => "aarch64-apple-darwin",
            (Arch::AArch64, Os::Linux) => "aarch64-unknown-linux-gnu",
            (Arch::X86_64, Os::MacOs) => "x86_64-apple-darwin",
            (Arch::X86_64, Os::Linux) => "x86_64-unknown-linux-gnu",
        }
    }

    pub fn sym(self, name: &str) -> String {
        match self.os {
            Os::MacOs => format!("_{name}"),
            Os::Linux => name.to_string(),
        }
    }

    pub fn local_label_prefix(self) -> &'static str {
        match self.os {
            Os::MacOs => "L",
            Os::Linux => ".L",
        }
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.triple())
    }
}
