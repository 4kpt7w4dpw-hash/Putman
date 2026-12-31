//! Undo for deleting, moving and trashing things in the collections tree.
//!
//! It remembers only the items touched and where they were, so edits made elsewhere in between
//! are kept.

use uuid::Uuid;

use super::collection::{example_owner_mut, sibling_list_mut, take_item};
use super::{restore_from_trash, Collection, CollectionItem, SavedExample};

#[derive(Clone, Debug, PartialEq)]
enum Step {
    /// Put a removed item back.
    Item { parent: Uuid, index: usize, item: Box<CollectionItem> },
    Example { request: Uuid, index: usize, example: Box<SavedExample> },
    /// Move an item back.
    Place { parent: Uuid, index: usize, id: Uuid },
    Trash { id: Uuid },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TreeUndo {
    /// What happened, e.g. "Deleted “Users”".
    pub label: String,
    steps: Vec<Step>,
}

/// Parent and position of a folder or request.
fn place_of(collections: &[Collection], id: Uuid) -> Option<(Uuid, usize, &CollectionItem)> {
    fn walk(items: &[CollectionItem], parent: Uuid, id: Uuid) -> Option<(Uuid, usize, &CollectionItem)> {
        items.iter().enumerate().find_map(|(i, item)| {
            if item.id() == id {
                return Some((parent, i, item));
            }
            match item {
                CollectionItem::Folder(f) => walk(&f.items, f.id, id),
                CollectionItem::Request(_) => None,
            }
        })
    }
    collections.iter().find_map(|c| walk(&c.items, c.id, id))
}

impl TreeUndo {
    /// Call before `ids` are deleted.
    pub fn before_delete(collections: &[Collection], ids: &[Uuid], label: String) -> Self {
        let steps = ids
            .iter()
            .filter_map(|&id| {
                if collections.iter().any(|c| c.id == id) {
                    return Some(Step::Trash { id });
                }
                if let Some((parent, index, item)) = place_of(collections, id) {
                    return Some(Step::Item { parent, index, item: Box::new(item.clone()) });
                }
                let (_, req, ex) = super::find_example_across(collections, id)?;
                let index = req.examples.iter().position(|e| e.id == id)?;
                Some(Step::Example { request: req.id, index, example: Box::new(ex.clone()) })
            })
            .collect();
        Self { label, steps }.in_undo_order()
    }

    /// Call before `ids` are moved.
    pub fn before_move(collections: &[Collection], ids: &[Uuid], label: String) -> Self {
        let steps = ids
            .iter()
            .filter_map(|&id| place_of(collections, id).map(|(parent, index, _)| Step::Place { parent, index, id }))
            .collect();
        Self { label, steps }.in_undo_order()
    }

    /// Lowest position first, so every item lands where it was.
    fn in_undo_order(mut self) -> Self {
        self.steps.sort_by_key(|s| match s {
            Step::Item { index, .. } | Step::Example { index, .. } | Step::Place { index, .. } => *index,
            Step::Trash { .. } => 0,
        });
        self
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// Returns how many items went back. An item whose folder is gone goes to its collection's
    /// root when that is known, and is skipped otherwise.
    pub fn apply(self, collections: &mut Vec<Collection>, trash: &mut Vec<Collection>) -> usize {
        // Items first: in a mixed selection the folder must be there before what was moved out of it.
        let mut waiting = self.steps;
        let mut done = 0;
        loop {
            let mut left = Vec::new();
            let before = waiting.len();
            for step in waiting {
                match put_back(step, collections, trash) {
                    Ok(()) => done += 1,
                    Err(step) => left.push(step),
                }
            }
            if left.is_empty() || left.len() == before {
                return done;
            }
            waiting = left;
        }
    }
}

fn put_back(step: Step, collections: &mut Vec<Collection>, trash: &mut Vec<Collection>) -> Result<(), Step> {
    match step {
        Step::Trash { id } => {
            if restore_from_trash(collections, trash, id) {
                Ok(())
            } else {
                Err(Step::Trash { id })
            }
        }
        Step::Item { parent, index, item } => {
            if place_of(collections, item.id()).is_some() {
                return Err(Step::Item { parent, index, item });
            }
            match sibling_list_mut(collections, parent) {
                Some(list) => {
                    list.insert(index.min(list.len()), *item);
                    Ok(())
                }
                None => Err(Step::Item { parent, index, item }),
            }
        }
        Step::Place { parent, index, id } => {
            if sibling_list_mut(collections, parent).is_none() || super::item_contains_id(collections, id, parent) {
                return Err(Step::Place { parent, index, id });
            }
            let Some(item) = take_item(collections, id) else {
                return Err(Step::Place { parent, index, id });
            };
            if let Some(list) = sibling_list_mut(collections, parent) {
                list.insert(index.min(list.len()), item);
            }
            Ok(())
        }
        Step::Example { request, index, example } => match example_owner_mut(collections, request) {
            Some(req) if req.examples.iter().all(|e| e.id != example.id) => {
                req.examples.insert(index.min(req.examples.len()), *example);
                Ok(())
            }
            _ => Err(Step::Example { request, index, example }),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{batch_move_items, remove_across, trash_collection, Folder, RequestDraft, ResponseView};

    fn req(name: &str) -> RequestDraft {
        RequestDraft { name: name.into(), ..Default::default() }
    }

    /// API: Outer(Inner(a, b), c), d(example)
    fn tree() -> (Vec<Collection>, [Uuid; 6]) {
        let (a, b, c, mut d) = (req("a"), req("b"), req("c"), req("d"));
        d.examples = vec![SavedExample::from_response("Found", &ResponseView::error("", vec![]))];
        let mut inner = Folder::new("Inner");
        let mut outer = Folder::new("Outer");
        let ids = [outer.id, inner.id, a.id, b.id, d.id, d.examples[0].id];
        inner.items = vec![CollectionItem::Request(a), CollectionItem::Request(b)];
        outer.items = vec![CollectionItem::Folder(inner), CollectionItem::Request(c)];
        let mut col = Collection::new("API");
        col.items = vec![CollectionItem::Folder(outer), CollectionItem::Request(d)];
        (vec![col], ids)
    }

    #[test]
    fn deleted_items_go_back_and_later_edits_stay() {
        let (mut cols, [outer, _, a, b, d, ex]) = tree();
        let want = cols.clone();
        let undo = TreeUndo::before_delete(&cols, &[b, a, ex, outer], "x".into());
        for id in [b, a, ex, outer] {
            assert!(remove_across(&mut cols, id));
        }
        cols[0].find_request_mut(d).unwrap().url = "https://edited".into();
        undo.apply(&mut cols, &mut vec![]);
        assert_eq!(cols[0].find_request(d).unwrap().url, "https://edited");
        cols[0].find_request_mut(d).unwrap().url = want[0].find_request(d).unwrap().url.clone();
        assert_eq!(cols, want);
    }

    #[test]
    fn moved_items_and_trashed_collections_go_back() {
        let (mut cols, [outer, inner, a, b, d, _]) = tree();
        let want = cols.clone();
        let col = cols[0].id;
        let undo = TreeUndo::before_move(&cols, &[inner, d], "x".into());
        assert_eq!(batch_move_items(&mut cols, &[inner], col), 1);
        assert_eq!(batch_move_items(&mut cols, &[d], inner), 1);
        assert_eq!(undo.apply(&mut cols, &mut vec![]), 2);
        assert_eq!(cols, want);

        let undo = TreeUndo::before_move(&cols, &[a, b], "x".into());
        assert_eq!(batch_move_items(&mut cols, &[a, b], outer), 2);
        undo.apply(&mut cols, &mut vec![]);
        assert_eq!(cols, want);

        let mut trash = vec![];
        let undo = TreeUndo::before_delete(&cols, &[col], "x".into());
        trash_collection(&mut cols, &mut trash, col);
        assert_eq!(undo.apply(&mut cols, &mut trash), 1);
        assert!(trash.is_empty());
        assert_eq!(cols, want);
    }
}
