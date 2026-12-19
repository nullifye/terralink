use std::{fmt, io};

/// Why a transfer ended. The apps turn these into words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The other side said no.
    Declined,
    /// Cancelled on this device.
    Cancelled,
    /// Cancelled on the other device.
    PeerCancelled,
    /// Nobody answered the request in time.
    TimedOut,
    NotEnoughSpace,
    /// A file over `MAX_FILE_BYTES`.
    TooLarge,
    /// Text over `MAX_TEXT_BYTES`.
    TextTooLong,
    /// Wi-Fi passwords, apps, or files and text together.
    Unsupported,
    /// Another transfer is running.
    Busy,
    /// No connection to the other device.
    Unreachable,
    /// Connected over Bluetooth, but no Wi-Fi link came about, and the files are too big.
    NoLink,
    /// The connection dropped.
    Lost,
    /// A file couldn't be read or written on this device.
    File,
    /// The file being sent changed size while it was read.
    FileChanged,
    /// Everything was sent, but the other device never confirmed it.
    Unconfirmed,
    /// The other side sent something that breaks the protocol.
    Protocol(&'static str),
    /// A problem on this device that isn't about a file.
    Internal,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// The way between the two devices is the problem, so being on the same, better Wi-Fi helps.
    pub fn is_network(&self) -> bool {
        matches!(self, Error::Unreachable | Error::NoLink | Error::Lost)
    }

    /// For the screen, the same in every app. `sending` is this device's part.
    pub fn explain(self, sending: bool) -> &'static str {
        match self {
            Error::Declined if sending => "The other device declined, or is busy.",
            Error::Declined => "You declined.",
            Error::Cancelled => "Cancelled.",
            Error::PeerCancelled => "Cancelled on the other device.",
            Error::TimedOut if sending => "Nobody answered on the other device.",
            Error::TimedOut => "Not answered in time.",
            Error::NotEnoughSpace if sending => "The other device doesn't have enough free space.",
            Error::NotEnoughSpace => "Not enough free space on this device.",
            Error::TooLarge => "Files can be up to 4 GB each.",
            Error::TextTooLong => "The text is too long. Send it as a file instead.",
            Error::Unsupported if sending => "The other device can't take this. If it has TerraLink, update it there.",
            Error::Unsupported => "Only files and text can be received.",
            Error::Busy => "Another transfer is running.",
            Error::Unreachable => "Couldn't connect. Put both devices on the same Wi-Fi.",
            Error::NoLink => "Couldn't make a Wi-Fi link between the devices. Put both on the same Wi-Fi.",
            Error::Lost => "The connection was lost. Send it again.",
            Error::File if sending => "A file couldn't be read.",
            Error::File => "A file couldn't be saved.",
            Error::FileChanged => "A file changed while it was being sent.",
            Error::Unconfirmed => "Sent, but the other device didn't confirm it. Check there.",
            Error::Protocol(_) => "The other device sent something unexpected.",
            Error::Internal => "Something went wrong. Try again.",
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Protocol(why) => write!(f, "protocol error: {why}"),
            other => write!(f, "{other:?}"),
        }
    }
}

impl std::error::Error for Error {}

/// Socket errors. File errors are mapped to `Error::File` where they happen.
impl From<io::Error> for Error {
    fn from(_: io::Error) -> Self {
        Error::Lost
    }
}
