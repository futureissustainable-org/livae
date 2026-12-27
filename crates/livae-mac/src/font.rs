//! Livae Sans, the app's own typeface (SIL Open Font License; the bundle carries it in Resources/Fonts and
//! Info.plist's ATSApplicationFontsPath registers it at launch). Outside the bundle (cargo run) the system font
//! stands in, so nothing breaks.

use std::cell::RefCell;
use std::collections::HashMap;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSFont, NSFontDescriptor, NSFontFeatureSelectorIdentifierKey, NSFontFeatureSettingsAttribute, NSFontFeatureTypeIdentifierKey,
    NSFontWeight, NSFontWeightBold, NSFontWeightMedium, NSFontWeightSemibold,
};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};

/// Face index for caching: 0 Regular, 1 Medium, 2 SemiBold, 3 Bold.
fn face_index(weight: NSFontWeight) -> u8 {
    let (medium, semibold, bold) = unsafe { (NSFontWeightMedium, NSFontWeightSemibold, NSFontWeightBold) };
    if weight >= bold {
        3
    } else if weight >= semibold {
        2
    } else if weight >= medium {
        1
    } else {
        0
    }
}

fn face_name(idx: u8) -> &'static str {
    match idx {
        3 => "LivaeSans-Bold",
        2 => "LivaeSans-SemiBold",
        1 => "LivaeSans-Medium",
        _ => "LivaeSans-Regular",
    }
}

thread_local! {
    /// Cached `NSFont` handles keyed by `(size_quarter_pt, face_index, tabular)` so repeated redraws avoid
    /// re-resolving fonts and CoreText feature descriptors every frame.
    static CACHE: RefCell<HashMap<(u32, u8, bool), Retained<NSFont>>> = RefCell::new(HashMap::new());
}

/// Livae Sans at `size` and `weight` (an AppKit weight such as `NSFontWeightMedium`; 0.0 is Regular).
pub fn sans(size: f64, weight: NSFontWeight) -> Retained<NSFont> {
    let key = ((size * 4.0).round() as u32, face_index(weight), false);
    CACHE.with(|c| {
        c.borrow_mut()
            .entry(key)
            .or_insert_with(|| {
                NSFont::fontWithName_size(&NSString::from_str(face_name(key.1)), size)
                    .unwrap_or_else(|| NSFont::systemFontOfSize_weight(size, weight))
            })
            .clone()
    })
}

/// Livae Sans Regular.
pub fn regular(size: f64) -> Retained<NSFont> {
    sans(size, 0.0)
}

/// Livae Sans with figures of one width (its tabular figures), for times and counters that change in place.
pub fn digits(size: f64, weight: NSFontWeight) -> Retained<NSFont> {
    let key = ((size * 4.0).round() as u32, face_index(weight), true);
    CACHE.with(|c| {
        c.borrow_mut()
            .entry(key)
            .or_insert_with(|| {
                let Some(base) = NSFont::fontWithName_size(&NSString::from_str(face_name(key.1)), size) else {
                    return NSFont::monospacedDigitSystemFontOfSize_weight(size, weight);
                };
                unsafe {
                    // Number spacing (type 6), monospaced numbers (selector 0): CoreText turns it into the font's `tnum`.
                    let kind = NSNumber::new_isize(6);
                    let selector = NSNumber::new_isize(0);
                    let keys: [&NSString; 2] = [NSFontFeatureTypeIdentifierKey, NSFontFeatureSelectorIdentifierKey];
                    let values: [&AnyObject; 2] = [kind.as_ref(), selector.as_ref()];
                    let feature = NSDictionary::<NSString, AnyObject>::from_slices(&keys, &values);
                    let features = NSArray::from_retained_slice(&[feature]);
                    let attrs = NSDictionary::<NSString, AnyObject>::from_slices(&[NSFontFeatureSettingsAttribute], &[features.as_ref()]);
                    let desc: Retained<NSFontDescriptor> = base.fontDescriptor().fontDescriptorByAddingAttributes(&attrs);
                    NSFont::fontWithDescriptor_size(&desc, size).unwrap_or(base)
                }
            })
            .clone()
    })
}
