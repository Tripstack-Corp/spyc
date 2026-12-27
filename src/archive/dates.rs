//! The dates of an archive's members. Each is whatever the archive says, which can
//! be before 1970, further off than this system tells time, or no date at all:
//! then it is `None`, and never a panic.

use std::time::{Duration, SystemTime};

/// The time `secs` after 1970 began, or before it.
fn time_at(secs: i64) -> Option<SystemTime> {
    let away = Duration::from_secs(secs.unsigned_abs());
    if secs < 0 {
        SystemTime::UNIX_EPOCH.checked_sub(away)
    } else {
        SystemTime::UNIX_EPOCH.checked_add(away)
    }
}

/// When the member of the tar header `header` was last changed: as its pax header
/// `told`, if that has a time. Beside one, `bsdtar` leaves another time in the
/// header, and GNU tar none.
pub fn of_tar(header: &tar::Header, told: Option<&[u8]>) -> Option<SystemTime> {
    let secs = match told {
        Some(told) => {
            let told = std::str::from_utf8(told).ok()?;
            told.split('.').next()?.parse().ok()?
        }
        // The crate reads one before 1970 as a number without a sign.
        None => header.mtime().ok()?.cast_signed(),
    };
    time_at(secs)
}

/// Give a new member the time `secs`. The crate writes one before 1970 as one
/// very far off.
pub fn set_in_tar(header: &mut tar::Header, secs: i64) {
    if let Ok(secs) = u64::try_from(secs) {
        header.set_mtime(secs);
        return;
    }
    let field = &mut header.as_old_mut().mtime;
    field.fill(0xff);
    field[4..].copy_from_slice(&secs.to_be_bytes());
}

/// A zip's DOS timestamp carries no timezone; every tool reads it as local wall
/// time. We take it as UTC so the same archive lists identically everywhere,
/// which matters more here than agreeing with the machine that wrote it.
///
/// The `.ok()?` chain is belt-and-braces, not the live guard: `zip` validates on
/// parse (`try_from_msdos(..).ok()`), so a corrupt DOS field reaches this as
/// `last_modified() == None` and never gets here. Reaching it would take
/// `DateTime::from_msdos_unchecked`, which is `unsafe`. The user-visible half —
/// a corrupt date lists with no mtime rather than an invented one — is pinned by
/// `an_impossible_date_reads_as_no_timestamp`.
pub fn of_zip(dt: zip::DateTime) -> Option<SystemTime> {
    let date = jiff::civil::Date::new(
        i16::try_from(dt.year()).ok()?,
        i8::try_from(dt.month()).ok()?,
        i8::try_from(dt.day()).ok()?,
    )
    .ok()?;
    let civil = date.at(
        i8::try_from(dt.hour()).ok()?,
        i8::try_from(dt.minute()).ok()?,
        i8::try_from(dt.second()).ok()?,
        0,
    );
    let secs = civil
        .to_zoned_datetime(jiff::tz::TimeZone::UTC)
        .ok()?
        .timestamp()
        .as_second();
    time_at(secs)
}
