//! The full inventory as TennoScope's collection page read it (`app/src/collection.ts`): which rows
//! a filter keeps, in what order, and what the band says they are worth. Pure, so it is tested
//! without a window.

use app_core::CollectionItemView;
use std::cmp::{Ordering, Reverse};
use warframe_domain::Category;

/// Rows per page: eight lines of three cards.
pub const PAGE: usize = 24;

/// The minimum-price steps, per copy. Each cuts off a band of a real account's held mods.
pub const MIN_PRICE_STEPS: [u32; 5] = [0, 3, 5, 10, 20];

/// The categories in the order the shields stand, with their tally letter and stable key.
pub const CATEGORIES: [(Category, &str, &str); 10] = [
    (Category::Frame, "F", "WARFRAMES"),
    (Category::Weapon, "A", "ARMAS"),
    (Category::Companion, "C", "COMPAÑEROS"),
    (Category::PrimePart, "P", "PIEZAS PRIME"),
    (Category::Relic, "R", "RELIQUIAS"),
    (Category::Resource, "S", "RECURSOS"),
    (Category::Blueprint, "B", "PLANOS"),
    (Category::Vehicle, "V", "VEHÍCULOS"),
    (Category::Mod, "M", "MODS"),
    (Category::Arcane, "N", "ARCANOS"),
];

/// A category's plural name in the active language.
pub fn category_label(category: Category) -> &'static str {
    match category {
        Category::Frame => tr!("WARFRAMES", "WARFRAMES"),
        Category::Weapon => tr!("ARMAS", "WEAPONS"),
        Category::Companion => tr!("COMPAÑEROS", "COMPANIONS"),
        Category::PrimePart => tr!("PIEZAS PRIME", "PRIME PARTS"),
        Category::Relic => tr!("RELIQUIAS", "RELICS"),
        Category::Resource => tr!("RECURSOS", "RESOURCES"),
        Category::Blueprint => tr!("PLANOS", "BLUEPRINTS"),
        Category::Vehicle => tr!("VEHÍCULOS", "VEHICLES"),
        Category::Mod => tr!("MODS", "MODS"),
        Category::Arcane => tr!("ARCANOS", "ARCANES"),
    }
}

/// A category's name on a card, in the singular.
pub fn category_name(category: Category) -> &'static str {
    match category {
        Category::Frame => tr!("WARFRAME", "WARFRAME"),
        Category::Weapon => tr!("ARMA", "WEAPON"),
        Category::Companion => tr!("COMPAÑERO", "COMPANION"),
        Category::PrimePart => tr!("PIEZA PRIME", "PRIME PART"),
        Category::Relic => tr!("RELIQUIA", "RELIC"),
        Category::Resource => tr!("RECURSO", "RESOURCE"),
        Category::Blueprint => tr!("PLANO", "BLUEPRINT"),
        Category::Vehicle => tr!("VEHÍCULO", "VEHICLE"),
        Category::Mod => tr!("MOD", "MOD"),
        Category::Arcane => tr!("ARCANO", "ARCANE"),
    }
}

fn category_rank(category: Category) -> usize {
    CATEGORIES
        .iter()
        .position(|(c, _, _)| *c == category)
        .unwrap_or(CATEGORIES.len())
}

/// What the inventory needs from a row, so the logic is tested without the core's view type.
pub trait Row {
    fn name(&self) -> &str;
    fn category(&self) -> Category;
    fn quantity(&self) -> u32;
    fn mastered(&self) -> bool;
    fn platinum(&self) -> Option<u32>;
    fn ducats(&self) -> Option<u32>;
    fn rank(&self) -> Option<u32>;
    fn max_rank(&self) -> Option<u32>;
    fn equipped(&self) -> Option<u32>;
    fn monthly_trades(&self) -> Option<u32>;
}

impl Row for CollectionItemView {
    fn name(&self) -> &str {
        CollectionItemView::name(self)
    }
    fn category(&self) -> Category {
        CollectionItemView::category(self)
    }
    fn quantity(&self) -> u32 {
        CollectionItemView::quantity(self)
    }
    fn mastered(&self) -> bool {
        CollectionItemView::mastered(self)
    }
    fn platinum(&self) -> Option<u32> {
        CollectionItemView::platinum(self)
    }
    fn ducats(&self) -> Option<u32> {
        CollectionItemView::ducats(self)
    }
    fn rank(&self) -> Option<u32> {
        CollectionItemView::rank(self)
    }
    fn max_rank(&self) -> Option<u32> {
        CollectionItemView::max_rank(self)
    }
    fn equipped(&self) -> Option<u32> {
        CollectionItemView::equipped(self)
    }
    fn monthly_trades(&self) -> Option<u32> {
        CollectionItemView::monthly_trades(self)
    }
}

/// The ownership tally: one of these at a time.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Ownership {
    #[default]
    All,
    Owned,
    Mastered,
    Missing,
    Tradeable,
}

impl Ownership {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Owned,
        Self::Mastered,
        Self::Missing,
        Self::Tradeable,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => tr!("TODO", "ALL"),
            Self::Owned => tr!("TENGO", "OWNED"),
            Self::Mastered => tr!("DOMINADO", "MASTERED"),
            Self::Missing => tr!("ME FALTA", "MISSING"),
            Self::Tradeable => tr!("COMERCIABLE", "TRADEABLE"),
        }
    }

    fn keeps(self, row: &impl Row) -> bool {
        match self {
            Self::All => true,
            Self::Owned => row.quantity() > 0,
            Self::Mastered => row.mastered(),
            Self::Missing => row.quantity() == 0,
            Self::Tradeable => row.platinum().is_some(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Sort {
    #[default]
    Name,
    Quantity,
    Category,
    Platinum,
    Ducats,
}

impl Sort {
    pub const ALL: [Self; 5] = [
        Self::Name,
        Self::Quantity,
        Self::Category,
        Self::Platinum,
        Self::Ducats,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Name => tr!("NOMBRE", "NAME"),
            Self::Quantity => tr!("CANTIDAD", "QUANTITY"),
            Self::Category => tr!("CATEGORÍA", "CATEGORY"),
            Self::Platinum => tr!("PLATINO", "PLATINUM"),
            Self::Ducats => tr!("DUCADOS", "DUCATS"),
        }
    }
}

/// Everything the register is narrowed by. Each filter narrows on its own and they combine.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filters {
    /// Lower-case search text.
    pub query: String,
    pub category: Option<Category>,
    pub ownership: Ownership,
    /// Two or more copies.
    pub spare: bool,
    pub unequipped: bool,
    pub unranked: bool,
    pub min_price: u32,
    pub sort: Sort,
}

/// Whether some copy on this row sits in no build. An unknown count never passes: gear whose use
/// is a loadout rather than a slot must not be offered as spare.
pub fn has_unequipped_copy(row: &impl Row) -> bool {
    row.equipped()
        .is_some_and(|equipped| equipped < row.quantity())
}

/// The unranked stack of a mod or arcane, which also holds every rank-0 copy.
pub fn is_unranked_upgrade(row: &impl Row) -> bool {
    row.rank().is_none() && matches!(row.category(), Category::Mod | Category::Arcane)
}

/// Whether the last inventory read counted installed copies. A read counts every row or none.
pub fn has_equip_data<R: Row>(rows: &[R]) -> bool {
    rows.iter().any(|row| row.equipped().is_some())
}

/// Whether one copy is priced at `min_price` or more. Above zero an unpriced row fails.
pub fn meets_min_price(row: &impl Row, min_price: u32) -> bool {
    min_price == 0 || row.platinum().is_some_and(|price| price >= min_price)
}

/// How the rank reads on a card, or `None` for the unranked stack.
pub fn rank_label(row: &impl Row) -> Option<String> {
    let rank = row.rank()?;
    Some(match row.max_rank() {
        Some(max) => trf!("RANGO {rank}/{max}", "RANK {rank}/{max}"),
        None => trf!("RANGO {rank}", "RANK {rank}"),
    })
}

/// Whether these copies are fully ranked, `None` when the ceiling is unknown.
pub fn at_max_rank(row: &impl Row) -> Option<bool> {
    Some(row.rank().unwrap_or(0) >= row.max_rank()?)
}

/// What the pile is worth, or `None` when the item has no price.
pub fn stack_value(row: &impl Row) -> Option<u64> {
    row.platinum()
        .map(|price| u64::from(price) * u64::from(row.quantity()))
}

/// What the pile is worth to a seller: the unit price over only as many copies as the market
/// completes in a month, and only if one copy clears `floor`. A missing count means none sell.
pub fn sellable_value(row: &impl Row, floor: u32) -> Option<u64> {
    let price = row.platinum()?;
    if price < floor {
        return Some(0);
    }
    let copies = row.quantity().min(row.monthly_trades().unwrap_or(0));
    Some(u64::from(price) * u64::from(copies))
}

fn mastery_eligible(category: Category) -> bool {
    matches!(
        category,
        Category::Frame | Category::Weapon | Category::Companion | Category::Vehicle
    )
}

/// The band's figures.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Totals {
    pub mastery_eligible: usize,
    pub mastered: usize,
    pub owned: usize,
    pub missing: usize,
    pub priced: usize,
    pub worth: u64,
    pub sellable: u64,
    pub sellable_count: usize,
    pub ducats: u64,
}

/// The collection's ownership, mastery and exchange-value figures, as `collectionTotals`.
pub fn totals<R: Row>(rows: &[R], floor: u32) -> Totals {
    let mut totals = Totals::default();
    for row in rows {
        if mastery_eligible(row.category()) {
            totals.mastery_eligible += 1;
            totals.mastered += usize::from(row.mastered());
        }
        if row.quantity() > 0 {
            totals.owned += 1;
        } else {
            totals.missing += 1;
        }
        totals.priced += usize::from(row.platinum().is_some());
        totals.worth += stack_value(row).unwrap_or(0);
        let sellable = sellable_value(row, floor).unwrap_or(0);
        totals.sellable += sellable;
        totals.sellable_count += usize::from(sellable > 0);
        if row.quantity() > 0
            && let Some(ducats) = row.ducats()
        {
            totals.ducats += u64::from(ducats) * u64::from(row.quantity());
        }
    }
    totals
}

fn by_name(left: &impl Row, right: &impl Row) -> Ordering {
    left.name()
        .to_lowercase()
        .cmp(&right.name().to_lowercase())
        .then_with(|| left.rank().cmp(&right.rank()))
}

/// The rows a set of filters keeps, as indices, in the chosen order. Unpriced rows sort last
/// under a value sort; ties fall back to the name.
pub fn select<R: Row>(rows: &[R], filters: &Filters) -> Vec<usize> {
    let query = filters.query.trim();
    let mut kept = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| query.is_empty() || crate::names::matches(row.name(), query))
        .filter(|(_, row)| filters.category.is_none_or(|c| row.category() == c))
        .filter(|(_, row)| filters.ownership.keeps(*row))
        .filter(|(_, row)| !filters.spare || row.quantity() >= 2)
        .filter(|(_, row)| !filters.unequipped || has_unequipped_copy(*row))
        .filter(|(_, row)| !filters.unranked || is_unranked_upgrade(*row))
        .filter(|(_, row)| meets_min_price(*row, filters.min_price))
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    kept.sort_by(|&l, &r| {
        let (left, right) = (&rows[l], &rows[r]);
        let first = match filters.sort {
            Sort::Name => Ordering::Equal,
            Sort::Quantity => Reverse(left.quantity()).cmp(&Reverse(right.quantity())),
            Sort::Category => category_rank(left.category()).cmp(&category_rank(right.category())),
            Sort::Platinum => Reverse(left.platinum()).cmp(&Reverse(right.platinum())),
            Sort::Ducats => Reverse(left.ducats()).cmp(&Reverse(right.ducats())),
        };
        first.then_with(|| by_name(left, right))
    });
    kept
}

/// The number of pages for a count of rows at a page size, never fewer than one.
pub fn pages(count: usize, size: usize) -> usize {
    count.div_ceil(size.max(1)).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Item {
        name: &'static str,
        category: Option<Category>,
        quantity: u32,
        mastered: bool,
        platinum: Option<u32>,
        ducats: Option<u32>,
        rank: Option<u32>,
        max_rank: Option<u32>,
        equipped: Option<u32>,
        monthly_trades: Option<u32>,
    }

    impl Row for Item {
        fn name(&self) -> &str {
            self.name
        }
        fn category(&self) -> Category {
            self.category.unwrap_or(Category::Resource)
        }
        fn quantity(&self) -> u32 {
            self.quantity
        }
        fn mastered(&self) -> bool {
            self.mastered
        }
        fn platinum(&self) -> Option<u32> {
            self.platinum
        }
        fn ducats(&self) -> Option<u32> {
            self.ducats
        }
        fn rank(&self) -> Option<u32> {
            self.rank
        }
        fn max_rank(&self) -> Option<u32> {
            self.max_rank
        }
        fn equipped(&self) -> Option<u32> {
            self.equipped
        }
        fn monthly_trades(&self) -> Option<u32> {
            self.monthly_trades
        }
    }

    fn sample() -> Vec<Item> {
        vec![
            Item {
                name: "Quickdraw",
                category: Some(Category::Mod),
                quantity: 182,
                platinum: Some(2),
                monthly_trades: Some(2),
                equipped: Some(1),
                ..Default::default()
            },
            Item {
                name: "Quickdraw",
                category: Some(Category::Mod),
                quantity: 1,
                rank: Some(3),
                max_rank: Some(3),
                platinum: Some(10),
                equipped: Some(1),
                ..Default::default()
            },
            Item {
                name: "Excalibur",
                category: Some(Category::Frame),
                quantity: 1,
                mastered: true,
                equipped: Some(0),
                ..Default::default()
            },
            Item {
                name: "Akarius Prime Receiver",
                category: Some(Category::PrimePart),
                quantity: 3,
                platinum: Some(25),
                ducats: Some(45),
                monthly_trades: Some(100),
                ..Default::default()
            },
            Item {
                name: "Braton",
                category: Some(Category::Weapon),
                quantity: 0,
                ducats: None,
                ..Default::default()
            },
            Item {
                name: "Scan Matter",
                category: Some(Category::Resource),
                quantity: 4,
                platinum: Some(240),
                ..Default::default()
            },
        ]
    }

    fn names(rows: &[Item], filters: &Filters) -> Vec<&'static str> {
        select(rows, filters)
            .into_iter()
            .map(|i| rows[i].name)
            .collect()
    }

    #[test]
    fn filters_narrow_on_their_own_and_combine() {
        let rows = sample();
        let all = Filters::default();
        assert_eq!(select(&rows, &all).len(), rows.len());
        let search = Filters {
            query: "quick".into(),
            ..Default::default()
        };
        assert_eq!(names(&rows, &search), ["Quickdraw", "Quickdraw"]);
        let frames = Filters {
            category: Some(Category::Frame),
            ..Default::default()
        };
        assert_eq!(names(&rows, &frames), ["Excalibur"]);
        let missing = Filters {
            ownership: Ownership::Missing,
            ..Default::default()
        };
        assert_eq!(names(&rows, &missing), ["Braton"]);
        let mastered = Filters {
            ownership: Ownership::Mastered,
            ..Default::default()
        };
        assert_eq!(names(&rows, &mastered), ["Excalibur"]);
        let seller = Filters {
            ownership: Ownership::Tradeable,
            spare: true,
            unequipped: true,
            min_price: 3,
            ..Default::default()
        };
        // Quickdraw is 2p, and neither Scan Matter nor the receivers have an equip count.
        assert_eq!(names(&rows, &seller), Vec::<&str>::new());
        let spare_mods = Filters {
            spare: true,
            unequipped: true,
            ..Default::default()
        };
        assert_eq!(names(&rows, &spare_mods), ["Quickdraw"]);
        let unranked = Filters {
            unranked: true,
            ..Default::default()
        };
        assert_eq!(select(&rows, &unranked), [0]);
    }

    #[test]
    fn copy_predicates_never_guess() {
        let rows = sample();
        assert!(has_unequipped_copy(&rows[0]));
        assert!(!has_unequipped_copy(&rows[1]));
        assert!(
            !has_unequipped_copy(&rows[5]),
            "an unknown count never passes"
        );
        assert!(is_unranked_upgrade(&rows[0]));
        assert!(!is_unranked_upgrade(&rows[1]));
        assert!(!is_unranked_upgrade(&rows[2]), "a frame is not an upgrade");
        assert!(meets_min_price(&rows[4], 0));
        assert!(!meets_min_price(&rows[4], 3), "unpriced fails above zero");
        assert!(meets_min_price(&rows[3], 20));
        assert!(has_equip_data(&rows));
        assert!(!has_equip_data(&rows[3..5]));
        assert_eq!(rank_label(&rows[1]).as_deref(), Some("RANGO 3/3"));
        assert_eq!(rank_label(&rows[0]), None);
        assert_eq!(at_max_rank(&rows[1]), Some(true));
        assert_eq!(at_max_rank(&rows[0]), None);
    }

    #[test]
    fn totals_count_worth_and_what_the_market_would_take() {
        let rows = sample();
        let totals = totals(&rows, 0);
        assert_eq!(totals.mastery_eligible, 2);
        assert_eq!(totals.mastered, 1);
        assert_eq!(totals.owned, 5);
        assert_eq!(totals.missing, 1);
        assert_eq!(totals.priced, 4);
        // 182*2 + 10 + 3*25 + 4*240
        assert_eq!(totals.worth, 364 + 10 + 75 + 960);
        // Quickdraw: two sell a month. Ranked Quickdraw and Scan Matter: none recorded.
        assert_eq!(totals.sellable, 4 + 75);
        assert_eq!(totals.sellable_count, 2);
        assert_eq!(totals.ducats, 135);
        assert_eq!(
            super::totals(&rows, 5).sellable,
            75,
            "the floor drops 2p copies"
        );
        assert_eq!(sellable_value(&rows[4], 0), None);
        assert_eq!(stack_value(&rows[3]), Some(75));
    }

    #[test]
    fn sorts_put_unpriced_last_and_break_ties_by_name() {
        let rows = sample();
        let by = |sort| {
            names(
                &rows,
                &Filters {
                    sort,
                    ..Default::default()
                },
            )
        };
        assert_eq!(
            by(Sort::Name),
            [
                "Akarius Prime Receiver",
                "Braton",
                "Excalibur",
                "Quickdraw",
                "Quickdraw",
                "Scan Matter"
            ]
        );
        assert_eq!(by(Sort::Quantity)[..2], ["Quickdraw", "Scan Matter"]);
        assert_eq!(
            by(Sort::Category)[..3],
            ["Excalibur", "Braton", "Akarius Prime Receiver"]
        );
        assert_eq!(
            by(Sort::Platinum),
            [
                "Scan Matter",
                "Akarius Prime Receiver",
                "Quickdraw",
                "Quickdraw",
                "Braton",
                "Excalibur"
            ]
        );
        assert_eq!(by(Sort::Ducats)[0], "Akarius Prime Receiver");
        // The unranked stack comes before its ranked copy.
        let platinum = select(
            &rows,
            &Filters {
                query: "quick".into(),
                ..Default::default()
            },
        );
        assert_eq!(platinum, [0, 1]);
        assert_eq!(pages(0, PAGE), 1);
        assert_eq!(pages(PAGE + 1, PAGE), 2);
    }
}
