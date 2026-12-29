//! Lazily evaluated named transformations shared by checks on the same response.
use super::criterion::Reach;
use crate::model::{ContractViolation, Outcome};
use std::{any::Any, collections::HashMap, rc::Rc, sync::Arc};

pub(super) type Cache = HashMap<usize, Box<dyn Any>>;
type Transform<O, V> = dyn Fn(&O) -> Result<V, ContractViolation> + Send + Sync;

/// A typed transformation. Clones refer to the same declaration.
pub struct SharedView<O, V>(Arc<Transform<O, V>>);

impl<O, V> Clone for SharedView<O, V> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<O, V: 'static> SharedView<O, V> {
    /// Declare once when constructing the criteria for a contract.
    pub fn new(
        transform: impl Fn(&O) -> Result<V, ContractViolation> + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(transform))
    }

    pub(super) fn value(&self, output: &O, cache: &mut Cache) -> Result<Rc<V>, ContractViolation> {
        // Each declaration owns its allocation for the lifetime of the criteria.
        // Only this evaluation borrows the cache; no sample can see another's result.
        let key = Arc::as_ptr(&self.0).cast::<()>() as usize;
        let entry = cache
            .entry(key)
            .or_insert_with(|| Box::new((self.0)(output).map(Rc::new)));
        entry
            .downcast_ref::<Result<Rc<V>, ContractViolation>>()
            .expect("view cache has its declaration's type")
            .clone()
    }
}

pub(super) type BoundCheck<O> = Box<
    dyn Fn(&O, &mut Reach<'_>) -> Result<(Outcome, Option<String>), ContractViolation>
        + Send
        + Sync,
>;

pub(super) type ViewCheck<O> =
    Box<dyn Fn(&O, &mut Reach<'_>) -> Result<Outcome, ContractViolation> + Send + Sync>;

pub(super) fn check<O: 'static, V: 'static>(
    view: SharedView<O, V>,
    predicate: impl Fn(&V) -> Outcome + Send + Sync + 'static,
) -> ViewCheck<O> {
    Box::new(move |output, reach| {
        view.value(output, &mut reach.views)
            .map(|v| predicate(v.as_ref()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::criteria::{CheckPolicy, Criteria, Criterion};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn two_criteria_share_successes_and_failures_only_within_one_sample() {
        let calls = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&calls);
        let shared = SharedView::new(move |output: &String| {
            count.fetch_add(1, Ordering::SeqCst);
            serde_json::from_str::<Vec<String>>(output)
                .map_err(|e| ContractViolation::new("items", e.to_string()))
        });
        let criterion = |name| {
            Criterion::meeting()
                .pass_rate(0.8)
                .name(name)
                .satisfies_view("items", CheckPolicy::default(), shared.clone(), |items| {
                    if items == &["a", "b"] {
                        Ok(())
                    } else {
                        Err(ContractViolation::new("items", "unexpected selection"))
                    }
                })
                .build()
        };
        let criteria = Criteria::of([criterion("one"), criterion("two")]);
        for (index, (response, pass, transform_failure)) in [
            (r#"["a","b"]"#, true, false),
            ("[]", false, false),
            ("broken", false, true),
        ]
        .into_iter()
        .enumerate()
        {
            let results = criteria.evaluate(&response.to_owned(), None);
            assert!(
                results
                    .iter()
                    .all(|r| r.passed() == pass && r.failed_transform == transform_failure)
            );
            assert_eq!(calls.load(Ordering::SeqCst), index + 1);
        }
    }
}
