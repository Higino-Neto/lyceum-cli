pub(super) const MAGIC: &[u8] = b"ITOLITLS";
pub(super) fn read(
    _data: &[u8],
    _warnings: &mut Vec<crate::report::Warning>,
) -> Result<crate::book::Book, crate::error::Error> {
    Err(crate::error::Error::UnknownFormat)
}
