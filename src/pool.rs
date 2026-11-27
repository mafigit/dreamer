use std::sync::Mutex;
use std::thread;

/// Run `f` over `items` on up to `n` threads; results keep the input order.
pub fn run<T: Send, R: Send>(items: Vec<T>, n: usize, f: impl Fn(T) -> R + Sync) -> Vec<R> {
    let workers = n.max(1).min(items.len().max(1));
    let queue = Mutex::new(items.into_iter().enumerate());
    let results = Mutex::new(Vec::new());
    thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| {
                loop {
                    let next = queue.lock().unwrap().next();
                    let Some((i, item)) = next else { break };
                    let r = f(item);
                    results.lock().unwrap().push((i, r));
                }
            });
        }
    });
    let mut r = results.into_inner().unwrap();
    r.sort_by_key(|x| x.0);
    r.into_iter().map(|x| x.1).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn keeps_order() {
        assert_eq!(super::run((0..50).collect(), 4, |x: i32| x * 2), (0..50).map(|x| x * 2).collect::<Vec<_>>());
        assert!(super::run(Vec::<i32>::new(), 4, |x| x).is_empty());
    }
}
