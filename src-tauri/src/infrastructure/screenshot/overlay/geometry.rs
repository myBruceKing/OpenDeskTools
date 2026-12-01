//! Physical-pixel hit testing and transforms shared by overlay input and painting.

use crate::infrastructure::screenshot::annotation::{Annotation, AnnotationTool};
use crate::infrastructure::screenshot::model::{PhysicalPoint, PhysicalRect};
use crate::infrastructure::screenshot::selection::SelectionHandle;

const HANDLE_HIT_RADIUS: i32 = 7;

pub(super) fn selection_handle_at(
    selection: PhysicalRect,
    point: PhysicalPoint,
) -> Option<SelectionHandle> {
    selection_handles(selection)
        .into_iter()
        .find_map(|(handle, center)| {
            ((point.x - center.x).abs() <= HANDLE_HIT_RADIUS
                && (point.y - center.y).abs() <= HANDLE_HIT_RADIUS)
                .then_some(handle)
        })
}

pub(super) fn selection_handles(selection: PhysicalRect) -> [(SelectionHandle, PhysicalPoint); 8] {
    let center_x = selection.left + (selection.right - selection.left) / 2;
    let center_y = selection.top + (selection.bottom - selection.top) / 2;
    [
        (
            SelectionHandle::TopLeft,
            PhysicalPoint::new(selection.left, selection.top),
        ),
        (
            SelectionHandle::Top,
            PhysicalPoint::new(center_x, selection.top),
        ),
        (
            SelectionHandle::TopRight,
            PhysicalPoint::new(selection.right - 1, selection.top),
        ),
        (
            SelectionHandle::Right,
            PhysicalPoint::new(selection.right - 1, center_y),
        ),
        (
            SelectionHandle::BottomRight,
            PhysicalPoint::new(selection.right - 1, selection.bottom - 1),
        ),
        (
            SelectionHandle::Bottom,
            PhysicalPoint::new(center_x, selection.bottom - 1),
        ),
        (
            SelectionHandle::BottomLeft,
            PhysicalPoint::new(selection.left, selection.bottom - 1),
        ),
        (
            SelectionHandle::Left,
            PhysicalPoint::new(selection.left, center_y),
        ),
    ]
}

pub(super) fn annotation_at(annotations: &[Annotation], point: PhysicalPoint) -> Option<usize> {
    annotations
        .iter()
        .enumerate()
        .rev()
        .find_map(|(index, annotation)| annotation_hit(annotation, point).then_some(index))
}

pub(super) fn annotation_resize_handle_at(
    annotation: &Annotation,
    point: PhysicalPoint,
) -> Option<SelectionHandle> {
    (annotation.tool == AnnotationTool::Rectangle)
        .then(|| annotation_bounds(annotation))
        .flatten()
        .and_then(|bounds| selection_handle_at(inflate_rect(bounds, 4), point))
}

fn annotation_hit(annotation: &Annotation, point: PhysicalPoint) -> bool {
    let Some(bounds) = annotation_bounds(annotation) else {
        return false;
    };
    match annotation.tool {
        AnnotationTool::Rectangle => rectangle_border_hit(
            bounds,
            point,
            i32::from(annotation.style.thickness).saturating_add(5),
        ),
        AnnotationTool::Mosaic | AnnotationTool::Text => inflate_rect(bounds, 6).contains(point),
        AnnotationTool::Arrow | AnnotationTool::Pen => annotation
            .points
            .windows(2)
            .any(|pair| distance_to_segment(point, pair[0], pair[1]) <= 8.0),
    }
}

fn rectangle_border_hit(bounds: PhysicalRect, point: PhysicalPoint, tolerance: i32) -> bool {
    let tolerance = tolerance.max(1);
    if !inflate_rect(bounds, tolerance).contains(point) {
        return false;
    }
    let inner = PhysicalRect::new(
        bounds.left.saturating_add(tolerance),
        bounds.top.saturating_add(tolerance),
        bounds.right.saturating_sub(tolerance),
        bounds.bottom.saturating_sub(tolerance),
    );
    match inner {
        Ok(inner) => !inner.contains(point),
        Err(_) => true,
    }
}

pub(super) fn annotation_bounds(annotation: &Annotation) -> Option<PhysicalRect> {
    let first = *annotation.points.first()?;
    if annotation.tool == AnnotationTool::Text {
        let character_count = annotation
            .text
            .as_deref()
            .map(|text| text.chars().count())
            .unwrap_or(1)
            .max(1) as i32;
        let width = (character_count * i32::from(annotation.style.font_size) * 3 / 5).max(24);
        let height = i32::from(annotation.style.font_size).saturating_add(8);
        return PhysicalRect::new(
            first.x,
            first.y,
            first.x.saturating_add(width),
            first.y.saturating_add(height),
        )
        .ok();
    }
    let (min_x, max_x, min_y, max_y) = annotation.points.iter().fold(
        (first.x, first.x, first.y, first.y),
        |(min_x, max_x, min_y, max_y), point| {
            (
                min_x.min(point.x),
                max_x.max(point.x),
                min_y.min(point.y),
                max_y.max(point.y),
            )
        },
    );
    PhysicalRect::new(
        min_x,
        min_y,
        max_x.saturating_add(1).max(min_x + 1),
        max_y.saturating_add(1).max(min_y + 1),
    )
    .ok()
}

pub(super) fn inflate_rect(rect: PhysicalRect, amount: i32) -> PhysicalRect {
    PhysicalRect {
        left: rect.left.saturating_sub(amount),
        top: rect.top.saturating_sub(amount),
        right: rect.right.saturating_add(amount),
        bottom: rect.bottom.saturating_add(amount),
    }
}

fn distance_to_segment(point: PhysicalPoint, start: PhysicalPoint, end: PhysicalPoint) -> f64 {
    let dx = f64::from(end.x - start.x);
    let dy = f64::from(end.y - start.y);
    if dx == 0.0 && dy == 0.0 {
        return (f64::from(point.x - start.x).powi(2) + f64::from(point.y - start.y).powi(2))
            .sqrt();
    }
    let projection = ((f64::from(point.x - start.x) * dx + f64::from(point.y - start.y) * dy)
        / (dx * dx + dy * dy))
        .clamp(0.0, 1.0);
    let closest_x = f64::from(start.x) + projection * dx;
    let closest_y = f64::from(start.y) + projection * dy;
    ((f64::from(point.x) - closest_x).powi(2) + (f64::from(point.y) - closest_y).powi(2)).sqrt()
}

pub(super) fn clamped_annotation_delta(
    points: &[PhysicalPoint],
    delta_x: i32,
    delta_y: i32,
    selection: PhysicalRect,
) -> (i32, i32) {
    let Some(first) = points.first() else {
        return (0, 0);
    };
    let (min_x, max_x, min_y, max_y) = points.iter().fold(
        (first.x, first.x, first.y, first.y),
        |(min_x, max_x, min_y, max_y), point| {
            (
                min_x.min(point.x),
                max_x.max(point.x),
                min_y.min(point.y),
                max_y.max(point.y),
            )
        },
    );
    (
        delta_x.clamp(selection.left - min_x, selection.right - 1 - max_x),
        delta_y.clamp(selection.top - min_y, selection.bottom - 1 - max_y),
    )
}

pub(super) fn resize_annotation(
    annotation: &mut Annotation,
    original_points: &[PhysicalPoint],
    original: PhysicalRect,
    resized: PhysicalRect,
) {
    if annotation.tool != AnnotationTool::Rectangle || original_points.len() != 2 {
        return;
    }
    annotation.points = original_points
        .iter()
        .map(|point| {
            PhysicalPoint::new(
                remap_axis(
                    point.x,
                    original.left,
                    original.right - 1,
                    resized.left,
                    resized.right - 1,
                ),
                remap_axis(
                    point.y,
                    original.top,
                    original.bottom - 1,
                    resized.top,
                    resized.bottom - 1,
                ),
            )
        })
        .collect();
}

fn remap_axis(value: i32, from_start: i32, from_end: i32, to_start: i32, to_end: i32) -> i32 {
    if from_start == from_end {
        return to_start;
    }
    let numerator = i64::from(value - from_start) * i64::from(to_end - to_start);
    let denominator = i64::from(from_end - from_start);
    to_start.saturating_add(i32::try_from(numerator / denominator).unwrap_or_default())
}

pub(super) fn translate_annotations(annotations: &mut [Annotation], delta_x: i32, delta_y: i32) {
    for annotation in annotations {
        for point in &mut annotation.points {
            point.x = point.x.saturating_add(delta_x);
            point.y = point.y.saturating_add(delta_y);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infrastructure::screenshot::annotation::AnnotationStyle;

    #[test]
    fn annotation_hit_prefers_visible_geometry_and_text_bounds() {
        let mut rectangle =
            Annotation::new(AnnotationTool::Rectangle, PhysicalPoint::new(100, 100));
        rectangle.update(PhysicalPoint::new(240, 180));
        let text = Annotation::text(
            PhysicalPoint::new(120, 120),
            "可移动文字".to_owned(),
            AnnotationStyle::default(),
        );
        assert!(annotation_hit(&rectangle, PhysicalPoint::new(160, 102)));
        assert!(!annotation_hit(&rectangle, PhysicalPoint::new(160, 140)));
        assert!(annotation_hit(&text, PhysicalPoint::new(130, 125)));
        assert!(!annotation_hit(&text, PhysicalPoint::new(100, 300)));
        assert_eq!(
            annotation_at(
                &[rectangle.clone(), text.clone()],
                PhysicalPoint::new(130, 125)
            ),
            Some(1)
        );
        assert_eq!(
            annotation_at(&[rectangle, text], PhysicalPoint::new(210, 160)),
            None
        );
    }

    #[test]
    fn annotation_drag_delta_stays_inside_selection() {
        let selection = PhysicalRect::new(0, 0, 200, 100).unwrap();
        let points = [PhysicalPoint::new(20, 30), PhysicalPoint::new(80, 70)];
        assert_eq!(
            clamped_annotation_delta(&points, -100, 100, selection),
            (-20, 29)
        );
    }

    #[test]
    fn selected_rectangle_exposes_resize_handles_and_preserves_drag_direction() {
        let mut rectangle = Annotation::new(AnnotationTool::Rectangle, PhysicalPoint::new(80, 70));
        rectangle.update(PhysicalPoint::new(20, 30));
        let original = annotation_bounds(&rectangle).unwrap();
        assert_eq!(
            annotation_resize_handle_at(&rectangle, PhysicalPoint::new(16, 26)),
            Some(SelectionHandle::TopLeft)
        );

        let original_points = rectangle.points.clone();
        let resized = PhysicalRect::new(10, 15, 101, 91).unwrap();
        resize_annotation(&mut rectangle, &original_points, original, resized);
        assert_eq!(
            rectangle.points,
            vec![PhysicalPoint::new(100, 90), PhysicalPoint::new(10, 15)]
        );
    }

    #[test]
    fn every_annotation_tool_can_be_hit_for_selection_and_movement() {
        let mut arrow = Annotation::new(AnnotationTool::Arrow, PhysicalPoint::new(10, 10));
        arrow.update(PhysicalPoint::new(80, 10));
        let mut pen = Annotation::new(AnnotationTool::Pen, PhysicalPoint::new(10, 30));
        pen.update(PhysicalPoint::new(80, 30));
        let text = Annotation::text(
            PhysicalPoint::new(10, 50),
            "文字".to_owned(),
            AnnotationStyle::default(),
        );
        let mut mosaic = Annotation::new(AnnotationTool::Mosaic, PhysicalPoint::new(10, 80));
        mosaic.update(PhysicalPoint::new(80, 110));
        let annotations = vec![arrow, pen, text, mosaic];

        assert_eq!(
            annotation_at(&annotations, PhysicalPoint::new(40, 10)),
            Some(0)
        );
        assert_eq!(
            annotation_at(&annotations, PhysicalPoint::new(40, 30)),
            Some(1)
        );
        assert_eq!(
            annotation_at(&annotations, PhysicalPoint::new(20, 55)),
            Some(2)
        );
        assert_eq!(
            annotation_at(&annotations, PhysicalPoint::new(40, 90)),
            Some(3)
        );
    }
}
