//! Persistent directory-relative storage requires Unix.
use std::fs::File;
use std::io::{self, ErrorKind};
use std::path::Path;
use uuid::Uuid;

pub fn lock(_: &Path, _: Uuid) -> io::Result<File> {
    Err(ErrorKind::Unsupported.into())
}
pub fn create(_: &File, _: &str) -> io::Result<File> {
    Err(ErrorKind::Unsupported.into())
}
pub fn open(_: &File, _: &str) -> io::Result<File> {
    Err(ErrorKind::Unsupported.into())
}
pub fn remove(_: &File, _: &str) -> io::Result<()> {
    Err(ErrorKind::Unsupported.into())
}
pub fn link_pending(_: &File, _: &str, _: &str) -> io::Result<()> {
    Err(ErrorKind::Unsupported.into())
}
pub fn publish(_: &File, _: &str) -> io::Result<()> {
    Err(ErrorKind::Unsupported.into())
}
pub fn entries(_: &File) -> io::Result<std::iter::Empty<io::Result<String>>> {
    Err(ErrorKind::Unsupported.into())
}
