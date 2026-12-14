//! The MTS-ESP client against a stand-in libMTS built from C here: a master
//! with 19-EDO on channel 0's own table, 12-EDO a quarter-tone sharp for the
//! rest, key 61 ignored, and a switch to drop the master.

use ichos_core::mts::MtsClient;
use ichos_core::tuning::Tuning;
use std::process::Command;

const STUB: &str = r#"
#include <math.h>
#include <stdbool.h>
static double table[128], channel0[128];
static int clients = 0;
static bool master = true;
static void fill(void) {
    for (int k = 0; k < 128; k++) {
        table[k] = 440.0 * pow(2.0, (k - 69 + 0.5) / 12.0);
        channel0[k] = 261.6255653 * pow(2.0, (k - 60) / 19.0);
    }
}
void MTS_RegisterClient(void) { fill(); clients++; }
void MTS_DeregisterClient(void) { clients--; }
bool MTS_HasMaster(void) { return master; }
bool MTS_ShouldFilterNote(char note, char channel) { return note == 61; }
bool MTS_ShouldFilterNoteMultiChannel(char note, char channel) { return note == 61 && channel == 0; }
const double *MTS_GetTuningTable(void) { return table; }
const double *MTS_GetMultiChannelTuningTable(char channel) { return channel0; }
bool MTS_UseMultiChannelTuning(char channel) { return channel == 0; }
const char *MTS_GetScaleName(void) { return "stand-in"; }
int stub_clients(void) { return clients; }
void stub_set_master(bool on) { master = on; }
"#;

#[test]
fn follows_a_master() {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("mts-stub");
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("stub.c");
    let lib = dir.join(if cfg!(target_os = "macos") {
        "libMTS.dylib"
    } else {
        "libMTS.so"
    });
    std::fs::write(&src, STUB).unwrap();
    let built = Command::new("cc")
        .args(["-shared", "-fPIC", "-o"])
        .arg(&lib)
        .arg(&src)
        .arg("-lm")
        .status();
    if !built.is_ok_and(|s| s.success()) || cfg!(target_os = "windows") {
        eprintln!("no C compiler: skipping");
        return;
    }

    // nothing installed at a missing path: a client without a master
    assert!(MtsClient::connect_to(&dir.join("missing")).is_err());

    let client = MtsClient::connect_to(&lib).unwrap();
    assert!(client.is_installed() && client.has_master());
    assert_eq!(client.scale_name().as_deref(), Some("stand-in"));
    // the shared table: a quarter-tone sharp, key 61 ignored
    let mut tuning = Tuning::equal();
    assert!(client.update(&mut tuning, None));
    assert!((tuning.pitch(69).unwrap() - 69.5).abs() < 1e-4);
    assert_eq!(tuning.pitch(61), None);
    // channel 0's own table (19-EDO), channel 1 back on the shared one
    assert!(client.update(&mut tuning, Some(0)));
    assert!((tuning.pitch(79).unwrap() - 72.0).abs() < 1e-3);
    assert_eq!(tuning.pitch(61), None);
    assert!(client.update(&mut tuning, Some(1)));
    assert!((tuning.pitch(60).unwrap() - 60.5).abs() < 1e-4);
    assert!(tuning.pitch(61).is_some());

    // registered while alive, deregistered when dropped; with the master
    // gone, update leaves the tuning alone
    // SAFETY: the stub's own helpers, with their C signatures
    #[allow(unsafe_code)]
    unsafe {
        let stub = libloading::Library::new(&lib).unwrap();
        let clients = *stub
            .get::<unsafe extern "C" fn() -> i32>(b"stub_clients\0")
            .unwrap();
        let set_master = *stub
            .get::<unsafe extern "C" fn(bool)>(b"stub_set_master\0")
            .unwrap();
        assert_eq!(clients(), 1);
        set_master(false);
        let before = tuning;
        assert!(!client.update(&mut tuning, None));
        assert_eq!(tuning, before);
        assert_eq!(client.scale_name(), None);
        drop(client);
        assert_eq!(clients(), 0);
    }
}
