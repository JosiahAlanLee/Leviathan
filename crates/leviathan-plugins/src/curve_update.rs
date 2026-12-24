// SPDX-License-Identifier: BSD-3-Clause
//! Only the owner builds or frees curves. Exchange one bank at a block boundary.
type Bank<K> = Vec<(K, Vec<(f64, f64)>, Option<usize>)>;

pub(crate) struct Writer<K> {
    tx: rtrb::Producer<Bank<K>>,
    old: rtrb::Consumer<Bank<K>>,
    pending: Option<Bank<K>>,
}
pub(crate) struct Reader<K> {
    rx: rtrb::Consumer<Bank<K>>,
    retire: rtrb::Producer<Bank<K>>,
}
pub(crate) fn pair<K>() -> (Writer<K>, Reader<K>) {
    let (tx, rx) = rtrb::RingBuffer::new(1);
    let (retire, old) = rtrb::RingBuffer::new(1);
    (
        Writer {
            tx,
            old,
            pending: None,
        },
        Reader { rx, retire },
    )
}
impl<K> Writer<K> {
    pub fn submit(&mut self, curves: Bank<K>) {
        self.pending = Some(curves);
        self.poll();
    }
    pub fn poll(&mut self) {
        let _ = self.old.pop();
        if self.tx.slots() != 0 {
            if let Some(bank) = self.pending.take() {
                let _ = self.tx.push(bank);
            }
        }
    }
}
impl<K> Reader<K> {
    pub fn swap(&mut self, current: &mut Bank<K>) {
        if self.retire.slots() != 0 {
            if let Ok(next) = self.rx.pop() {
                // This is the only producer and we reserved space above.
                let _ = self.retire.push(std::mem::replace(current, next));
            }
        }
    }
}

#[cfg(all(test, feature = "test-plugin"))]
mod tests {
    use crate::{load_test_gain, Transport, BLOCK};
    use std::collections::BTreeMap;

    #[test]
    fn replacing_clap_curves_does_not_require_a_reload() {
        let (mut plugin, mut stage) = load_test_gain(None);
        let id = plugin.params()[0].id.get();
        let curve = |v| BTreeMap::from([(id, vec![(0., v)])]);
        assert!(plugin.replace_curves(&curve(f64::NAN)).is_err());
        plugin.replace_curves(&curve(0.25)).unwrap();
        plugin.replace_curves(&curve(0.75)).unwrap();
        for gain in [0.25, 0.75] {
            for _ in 0..BLOCK * 2 {
                stage.push([1., 1.], Transport::default());
            }
            assert_eq!(stage.output(), [gain, gain]);
            plugin.idle();
        }
    }
}
