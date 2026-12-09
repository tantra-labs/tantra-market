//! Unit tests for the instrument master and corporate actions engine.
//!
//! The upstream source crate had no test suite; these tests lock in the
//! byte-slice loader contract introduced by the WASM-purification refactor
//! (no filesystem access inside this crate) and gap 0015 invariants.

use chrono::NaiveDate;
use proptest::prelude::*;
use rust_decimal::Decimal;
use tantra_core::{Exchange, Price};
use tantra_market_compute::finance::normalizer::{
    CorporateActionEvent, CorporateActionType, CorporateActions, InstrumentMaster,
    InstrumentMasterEntry, InstrumentMasterError,
};

const ZERODHA_CSV: &str = concat!(
    "instrument_token,exchange_token,tradingsymbol,name,last_price,expiry,strike,tick_size,lot_size,instrument_type,segment,exchange\n",
    "408065,1234,INFY,Infosys,1600.00,,,0.05,1,EQ,NSE,NSE\n",
    "999001,777,,Blank Symbol,,,,,0.05,EQ,NSE,NSE\n",
    "11536,604,TCS,Tata Consultancy,4000.00,,,0.05,1,EQ,BSE,BSE\n"
);

const NSE_EQUITY_CSV: &str = concat!(
    "SYMBOL,SERIES,DATE_OF_LISTING,PAID_UP_VALUE,MARKET_LOT,ISIN_NUMBER,FACE_VALUE\n",
    "RELIANCE,EQ,01-Jul-1980,10,1,INE002A01018,10.0\n",
    "TESTDEL,BE,01-Jan-2026,10,1,INE999A01019,1.0\n"
);

const UPSTOX_JSON: &str = r#"[
  {
    "instrument_token": "2048065",
    "exchange_token": "1234",
    "trading_symbol": "ONGC",
    "name": "Oil & Natural Gas",
    "expiry": null,
    "strike": null,
    "tick_size": "0.05",
    "lot_size": "75",
    "instrument_type": "EQUITY",
    "segment": "EQ",
    "exchange": "NSE"
  }
]"#;

fn d(s: &str) -> Decimal {
    s.parse().expect("exact decimal")
}

#[test]
fn zerodha_csv_payload_populates_token_symbol_and_lot_lookup() {
    let mut master = InstrumentMaster::new();
    let count = master.load_zerodha_csv(ZERODHA_CSV.as_bytes()).unwrap();
    // The row with an empty tradingsymbol is skipped.
    assert_eq!(count, 2);
    assert_eq!(master.len(), 2);

    let infy = master.by_token("408065").expect("token index").clone();
    assert_eq!(infy.symbol(), "INFY");
    assert_eq!(infy.exchange(), Exchange::Nse);

    assert_eq!(master.by_symbol("INFY"), Some(&infy));

    let entry = master.entry(&infy).expect("entry");
    assert_eq!(entry.lot_size, Some(1));
    assert_eq!(
        entry.tick_size.map(|p| p.value()),
        Some(Decimal::from_str_exact("0.05").unwrap())
    );

    let tcs = master.by_symbol("TCS").expect("symbol index");
    assert_eq!(master.resolve_tick_size(tcs).unwrap().value(), d("0.05"));
    assert_eq!(master.resolve_lot_size(tcs), Some(1));
    assert!(master.resolve_lot_size(&infy).is_some());
}

#[test]
fn cross_listed_exchange_symbols_do_not_collide() {
    let mut master = InstrumentMaster::new();
    master.add(InstrumentMasterEntry {
        exchange: Exchange::Nse,
        symbol: "RELIANCE".into(),
        token: Some("738561".into()),
        isin: Some("INE002A01018".into()),
        instrument_type: Some("EQ".into()),
        lot_size: Some(1),
        tick_size: Some(Price::try_new(d("0.05")).unwrap()),
        freeze_qty: None,
    });
    master.add(InstrumentMasterEntry {
        exchange: Exchange::Bse,
        symbol: "RELIANCE".into(),
        token: Some("500325".into()),
        isin: Some("INE002A01018".into()),
        instrument_type: Some("EQ".into()),
        lot_size: Some(1),
        tick_size: Some(Price::try_new(d("0.05")).unwrap()),
        freeze_qty: None,
    });

    assert_eq!(master.len(), 2);
    // Ambiguous bare symbol lookup returns None; exchange-qualified succeeds.
    assert_eq!(master.by_symbol("RELIANCE"), None);
    let nse = master
        .try_by_exchange_symbol(Exchange::Nse, "reliance")
        .unwrap();
    let bse = master
        .try_by_exchange_symbol(Exchange::Bse, "RELIANCE")
        .unwrap();
    assert_ne!(nse, bse);
    assert_eq!(nse.exchange(), Exchange::Nse);
    assert_eq!(bse.exchange(), Exchange::Bse);

    // ISIN returns both deterministically with NSE first.
    let all = master.all_by_isin("INE002A01018");
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].exchange(), Exchange::Nse);
    assert_eq!(all[1].exchange(), Exchange::Bse);
    assert_eq!(master.by_isin("INE002A01018"), Some(&all[0]));
}

#[test]
fn empty_and_whitespace_token_or_isin_strip_to_none_and_error_when_required() {
    let mut master = InstrumentMaster::new();
    master.add(InstrumentMasterEntry {
        exchange: Exchange::Nse,
        symbol: "SBIN".into(),
        token: Some("   ".into()),
        isin: Some("".into()),
        instrument_type: None,
        lot_size: None,
        tick_size: None,
        freeze_qty: None,
    });

    let id = master
        .try_by_exchange_symbol(Exchange::Nse, "SBIN")
        .unwrap()
        .clone();
    let entry = master.entry(&id).unwrap();
    assert_eq!(entry.token, None);
    assert_eq!(entry.isin, None);
    assert_eq!(master.by_token(""), None);
    assert_eq!(master.by_token("  "), None);
    assert!(matches!(
        master.try_by_token(""),
        Err(InstrumentMasterError::MissingToken(_))
    ));
    assert!(matches!(
        master.try_by_token("999999"),
        Err(InstrumentMasterError::NotFound(_))
    ));
    assert!(matches!(
        master.require_token(Exchange::Nse, "SBIN"),
        Err(InstrumentMasterError::MissingToken(_))
    ));
}

#[test]
fn upstox_json_payload_populates_lot_size_and_symbol() {
    let mut master = InstrumentMaster::new();
    let count = master.load_upstox_json(UPSTOX_JSON.as_bytes()).unwrap();
    assert_eq!(count, 1);

    let ongc = master.by_token("2048065").expect("token").clone();
    assert_eq!(ongc.symbol(), "ONGC");
    let entry = master.entry(&ongc).unwrap();
    assert_eq!(entry.lot_size, Some(75));
    assert_eq!(master.resolve_tick_size(&ongc).unwrap().value(), d("0.05"));
}

#[test]
fn nse_equity_csv_payload_maps_isin_and_series() {
    let mut master = InstrumentMaster::new();
    let count = master
        .load_nse_equity_csv(NSE_EQUITY_CSV.as_bytes())
        .unwrap();
    assert_eq!(count, 2, "both non-empty SYMBOL rows are imported");

    let reliance = master.by_isin("INE002A01018").expect("ISIN index").clone();
    assert_eq!(reliance.symbol(), "RELIANCE");

    let be_entry = master.by_isin("INE999A01019").expect("BE ISIN").clone();
    let entry: &InstrumentMasterEntry = master.entry(&be_entry).unwrap();
    assert_eq!(entry.instrument_type.as_deref(), Some("BE"));
}

#[test]
fn master_export_import_round_trips_every_entry() {
    let mut master = InstrumentMaster::new();
    master.load_zerodha_csv(ZERODHA_CSV.as_bytes()).unwrap();

    let exported = master.export_master();
    assert_eq!(exported.len(), 2);

    let mut restored = InstrumentMaster::new();
    restored.import_master(&exported);
    assert_eq!(restored.len(), 2);
    assert_eq!(restored.by_token("11536").map(|i| i.symbol()), Some("TCS"));
    assert_eq!(restored.export_master(), master.export_master());
}

#[test]
fn corporate_actions_split_and_bonus_compose_multiplicative_adjustment() {
    let date_of_split = NaiveDate::from_ymd_opt(2025, 6, 2).unwrap();
    let date_of_bonus = NaiveDate::from_ymd_opt(2024, 9, 1).unwrap();

    let mut actions = CorporateActions::new();
    actions.add_event(CorporateActionEvent {
        isin: "INE002A01018".into(),
        event_type: CorporateActionType::Split {
            old_shares: 1,
            new_shares: 2,
        },
        effective_date: date_of_split,
        announcement_date: None,
        record_date: None,
    });
    actions.add_event(CorporateActionEvent {
        isin: "INE002A01018".into(),
        event_type: CorporateActionType::Bonus {
            bonus_ratio_num: 1,
            bonus_ratio_den: 3,
        },
        effective_date: date_of_bonus,
        announcement_date: None,
        record_date: None,
    });

    // Factor formula: den / (num + den) = 3 / 4.
    let bonus_only = actions.adjustment_factor("INE002A01018", date_of_bonus);
    assert_eq!(bonus_only, d("0.75"));

    // Bonus (0.75) * Split (1/2 = 0.5) = 0.375.
    let both = actions.adjustment_factor(
        "INE002A01018",
        NaiveDate::from_ymd_opt(2025, 12, 31).unwrap(),
    );
    assert_eq!(both, d("0.375"));

    // Far before every event: factor 1.
    assert_eq!(
        actions.adjustment_factor("INE002A01018", NaiveDate::from_ymd_opt(2020, 1, 1).unwrap()),
        Decimal::ONE
    );
}

#[test]
fn corporate_actions_adjust_price_scales_the_historical_price() {
    let mut actions = CorporateActions::new();
    actions.add_event(CorporateActionEvent {
        isin: "INE123A01018".into(),
        event_type: CorporateActionType::Split {
            old_shares: 1,
            new_shares: 10,
        },
        effective_date: NaiveDate::from_ymd_opt(2026, 1, 5).unwrap(),
        announcement_date: None,
        record_date: None,
    });

    let historical = Price::try_new(Decimal::from(1_000)).unwrap();
    let adjusted = actions.adjust_price(
        "INE123A01018",
        historical,
        NaiveDate::from_ymd_opt(2026, 2, 1).unwrap(),
    );
    assert_eq!(adjusted.value(), Decimal::from(100));
}

proptest! {
    #[test]
    fn proptest_insertion_order_independence(perm in Just(vec![0usize, 1, 2, 3]).prop_shuffle()) {
        let base_entries = vec![
            InstrumentMasterEntry {
                exchange: Exchange::Bse,
                symbol: "INFY".into(),
                token: Some("500209".into()),
                isin: Some("INE009A01021".into()),
                instrument_type: Some("EQ".into()),
                lot_size: Some(1),
                tick_size: Some(Price::try_new(d("0.05")).unwrap()),
                freeze_qty: None,
            },
            InstrumentMasterEntry {
                exchange: Exchange::Nse,
                symbol: "INFY".into(),
                token: Some("408065".into()),
                isin: Some("INE009A01021".into()),
                instrument_type: Some("EQ".into()),
                lot_size: Some(1),
                tick_size: Some(Price::try_new(d("0.05")).unwrap()),
                freeze_qty: None,
            },
            InstrumentMasterEntry {
                exchange: Exchange::Nse,
                symbol: "TCS".into(),
                token: Some("2953217".into()),
                isin: Some("INE467B01029".into()),
                instrument_type: Some("EQ".into()),
                lot_size: Some(1),
                tick_size: Some(Price::try_new(d("0.05")).unwrap()),
                freeze_qty: None,
            },
            InstrumentMasterEntry {
                exchange: Exchange::Mcx,
                symbol: "CRUDEOIL26JUNFUT".into(),
                token: Some("430001".into()),
                isin: None,
                instrument_type: Some("FUTCOM".into()),
                lot_size: Some(100),
                tick_size: Some(Price::try_new(d("1")).unwrap()),
                freeze_qty: None,
            },
        ];

        let mut canonical = InstrumentMaster::new();
        for e in &base_entries {
            canonical.add(e.clone());
        }

        let mut shuffled = InstrumentMaster::new();
        for idx in perm {
            shuffled.add(base_entries[idx].clone());
        }

        prop_assert_eq!(shuffled.export_master(), canonical.export_master());
        prop_assert_eq!(shuffled.by_isin("INE009A01021"), canonical.by_isin("INE009A01021"));
        prop_assert_eq!(shuffled.all_by_isin("INE009A01021"), canonical.all_by_isin("INE009A01021"));
    }
}
