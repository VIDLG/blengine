//! Every predicate, and the two facts that are easy to get wrong: absent RSSI and masked payloads.

use blehub::ManufacturerDataFilter;

use super::*;

fn options() -> ScanOptions {
    ScanOptions::default()
}

fn facts<'a>(name: Option<&'a str>, rssi: Option<i16>) -> Facts<'a> {
    Facts {
        local_name: name,
        rssi,
        manufacturer_data: &[],
    }
}

#[test]
fn an_empty_filter_accepts_everything() {
    assert!(matches(&options(), facts(None, None)));
    assert!(matches(&options(), facts(Some("Any"), Some(-90))));
}

#[test]
fn a_name_prefix_requires_a_name() {
    let mut filter = options();
    filter.name_prefix = Some("BleHub".to_owned());
    assert!(matches(&filter, facts(Some("BleHubMultiRfV2DKA"), None)));
    // An advertisement with no name at all is not a prefix match.
    assert!(!matches(&filter, facts(None, None)));
    assert!(!matches(&filter, facts(Some("OtherHub"), None)));
}

#[test]
fn an_exact_name_is_equality_not_a_prefix() {
    let mut filter = options();
    filter.exact_name = Some("BleHub".to_owned());
    assert!(matches(&filter, facts(Some("BleHub"), None)));
    assert!(!matches(&filter, facts(Some("BleHub2"), None)));
    assert!(!matches(&filter, facts(None, None)));
}

#[test]
fn an_absent_rssi_never_satisfies_a_minimum() {
    let mut filter = options();
    filter.min_rssi = Some(-70);
    assert!(matches(&filter, facts(None, Some(-60))));
    assert!(matches(&filter, facts(None, Some(-70))));
    assert!(!matches(&filter, facts(None, Some(-71))));
    // Guessing a strength the peer did not report would be a claim it never made.
    assert!(!matches(&filter, facts(None, None)));
}

#[test]
fn a_company_id_matches_any_entry_with_that_company() {
    let mut filter = options();
    filter.company_id = Some(0x004c);
    let entries = [
        ManufacturerData {
            company_id: 0x0059,
            payload: vec![1],
        },
        ManufacturerData {
            company_id: 0x004c,
            payload: vec![2],
        },
    ];
    let observed = Facts {
        local_name: None,
        rssi: None,
        manufacturer_data: &entries,
    };
    assert!(matches(&filter, observed));
    filter.company_id = Some(0x1234);
    assert!(!matches(&filter, observed));
}

#[test]
fn a_manufacturer_payload_matches_by_prefix_or_mask() {
    fn check(filter: &ScanOptions, company_id: u16, payload: Vec<u8>) -> bool {
        let entries = [ManufacturerData {
            company_id,
            payload,
        }];
        matches(
            filter,
            Facts {
                local_name: None,
                rssi: None,
                manufacturer_data: &entries,
            },
        )
    }

    let mut filter = options();
    filter.manufacturer_data = Some(ManufacturerDataFilter {
        company_id: 0x0059,
        data: vec![0x0a, 0x0b],
        mask: None,
    });
    assert!(check(&filter, 0x0059, vec![0x0a, 0x0b, 0xff]));
    // A shorter payload cannot contain the prefix.
    assert!(!check(&filter, 0x0059, vec![0x0a]));
    // A different company is not the same entry, whatever the payload says.
    assert!(!check(&filter, 0x004c, vec![0x0a, 0x0b]));

    // Masked equality: only the masked bits are compared.
    filter.manufacturer_data = Some(ManufacturerDataFilter {
        company_id: 0x0059,
        data: vec![0x0a],
        mask: Some(vec![0xf0]),
    });
    assert!(check(&filter, 0x0059, vec![0x0f]));
    assert!(!check(&filter, 0x0059, vec![0x1f]));
    // A mask of the wrong length is not a partial comparison.
    filter.manufacturer_data = Some(ManufacturerDataFilter {
        company_id: 0x0059,
        data: vec![0x0a],
        mask: Some(vec![0xf0, 0x0f]),
    });
    assert!(!check(&filter, 0x0059, vec![0x0a]));
}

#[test]
fn an_unparsed_manufacturer_section_matches_no_manufacturer_filter() {
    let mut filter = options();
    filter.company_id = Some(0x0059);
    // Android's seam does not parse the sections; the refusal happens at dispatch, and this is what
    // the predicate would answer if it ever saw one.
    assert!(!matches(&filter, facts(Some("BleHub"), Some(-40))));
}
