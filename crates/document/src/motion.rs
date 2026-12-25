//! Where elements move and fade to, worked out ahead so that the page needn't be painted for every step.
use blitz_dom::{BaseDocument, Motion, Node};
use blitz_traits::node_id::NodeId;
use kurbo::{Affine, Vec2};
use std::collections::HashMap;
use std::ops::RangeInclusive;
use style::animation::{Animation, AnimationState, ElementAnimationSet, KeyframesIterationState};
use style::properties::animated_properties::AnimationValue;
use style::properties::generated::longhands::animation_direction::single_value::computed_value::T as Direction;
use style::properties::{LonghandId, PropertyDeclarationId};
use style::values::specified::box_::{DisplayInside, DisplayOutside};

/// In milliseconds.
const STEP: f64 = 1000.0 / 60.0;
/// Longer ones get longer steps.
const MOST_STEPS: f64 = 120.0;
/// As a cosine. What lies between two steps is drawn smaller the more they turn.
const FARTHEST_TURN: f64 = 0.96;

/// The values an animation of a script's gives one property, at even steps of time.
pub struct Track {
    /// Of the animation, which may have several.
    pub id: u32,
    pub property: String,
    css: Vec<String>,
    values: Vec<AnimationValue>,
    pub span: Span,
    /// Which of its values was last set on the element's style.
    set: Option<usize>,
}

/// In milliseconds.
#[derive(Clone, Copy)]
pub struct Span {
    pub start: f64,
    pub end: f64,
    pub repeats: bool,
}

impl Track {
    /// Nothing unless all it does is move, turn, scale or fade. `values` has each on a line.
    pub fn new(
        doc: &BaseDocument,
        id: u32,
        property: &str,
        values: &str,
        span: Span,
    ) -> Option<Self> {
        let css: Vec<String> = values.lines().map(String::from).collect();
        let values = css.iter().map(|value| doc.motion_value(property, value));
        Some(Self {
            id,
            property: property.into(),
            values: values.collect::<Option<_>>()?,
            css,
            span,
            set: None,
        })
    }

    fn index(&self, now: f64) -> usize {
        let last = self.css.len() - 1;
        let Span {
            start,
            end,
            repeats,
        } = self.span;
        let mut at = ((now - start) / (end - start)).max(0.0);
        if repeats {
            at %= 1.0;
        }
        ((at * last as f64).round() as usize).min(last)
    }

    /// The property and what to set it to at `now`, unless the element's style has that already.
    pub fn css_to_set(&mut self, now: f64) -> Option<(&str, &str)> {
        let index = self.index(now);
        (self.set.replace(index) != Some(index))
            .then(|| (self.property.as_str(), self.css[index].as_str()))
    }
}

fn is_move(property: PropertyDeclarationId<'_>) -> bool {
    use LonghandId::{Opacity, Rotate, Scale, Transform, Translate};
    let PropertyDeclarationId::Longhand(id) = property else {
        return false;
    };
    matches!(id, Opacity | Rotate | Scale | Transform | Translate)
}

pub fn is_running(state: &AnimationState) -> bool {
    matches!(state, AnimationState::Pending | AnimationState::Running)
}

fn span_of(animation: &Animation) -> Span {
    let Animation {
        started_at,
        duration,
        ..
    } = *animation;
    let is_there_and_back = matches!(
        animation.direction,
        Direction::Alternate | Direction::AlternateReverse
    );
    let (rounds, repeats) = match animation.iteration_state {
        KeyframesIterationState::Finite(done, all) => (all - done, false),
        KeyframesIterationState::Infinite(_) => (1.0 + is_there_and_back as u8 as f64, true),
    };
    let delay = match animation.state {
        AnimationState::Pending => animation.delay.max(0.0),
        _ => 0.0,
    };
    Span {
        start: (started_at - delay) * 1e3,
        end: (started_at + rounds * duration) * 1e3,
        repeats,
    }
}

struct Mover<'a> {
    node: &'a Node,
    /// What style sheets have it do.
    set: ElementAnimationSet,
    tracks: &'a [Track],
}

impl Mover<'_> {
    fn values_at(&mut self, now: f64) -> Vec<AnimationValue> {
        let seconds = now / 1e3;
        for animation in &mut self.set.animations {
            if animation.started_at <= seconds {
                animation.state = AnimationState::Running;
            }
            while animation.iterate_if_necessary(seconds) {}
        }
        let animated = self.set.get_value_map_for_active_animations(seconds);
        let transitions = self.set.transitions.iter();
        let tracks = self.tracks.iter();
        animated
            .into_iter()
            .flat_map(|map| map.into_iter().map(|(_, value)| value))
            .chain(tracks.map(|track| track.values[track.index(now)].clone()))
            .chain(transitions.map(|t| t.calculate_value(seconds)))
            .collect()
    }

    fn motion(mut self, scale: f32) -> Option<Motion> {
        let styles = self.node.primary_styles()?;
        let display = styles.get_box().display;
        // An inline box is painted with the text around it.
        if display.outside() == DisplayOutside::Inline && display.inside() == DisplayInside::Flow {
            return None;
        }
        let transitions = self.set.transitions.iter().map(|t| Span {
            start: (t.start_time - t.delay.max(0.0)) * 1e3,
            end: (t.start_time + t.property_animation.duration) * 1e3,
            repeats: false,
        });
        let animations = self.set.animations.iter().map(span_of);
        let spans = transitions
            .chain(animations)
            .chain(self.tracks.iter().map(|track| track.span));
        let all = spans.reduce(|a, b| Span {
            start: a.start.min(b.start),
            end: a.end.max(b.end),
            repeats: a.repeats || b.repeats,
        })?;
        let parts = self.set.transitions.len() + self.set.animations.len() + self.tracks.len();
        let length = all.end - all.start;
        if all.repeats && parts > 1 || length <= 0.0 {
            return None;
        }
        let steps = (length / STEP).ceil().min(MOST_STEPS);
        let mut look = styles.get_box().clone();
        let mut opacity = styles.get_effects().opacity;
        let frames = (0..=steps as usize).map(|i| {
            // What an animation ends with is gone once it has ended.
            let now = (all.start + i as f64 * length / steps).min(all.end - 0.01);
            for value in self.values_at(now) {
                match value {
                    AnimationValue::Transform(v) => look.transform = v,
                    AnimationValue::Translate(v) => look.translate = v,
                    AnimationValue::Rotate(v) => look.rotate = v,
                    AnimationValue::Scale(v) => look.scale = v,
                    AnimationValue::Opacity(v) => opacity = v,
                    _ => {}
                }
            }
            let transform = self.node.transform_with(&look, scale);
            (transform.unwrap_or_default(), opacity)
        });
        let motion = Motion {
            start: all.start,
            step: length / steps,
            frames: frames.collect(),
            repeats: all.repeats,
        };
        let is_turned = !motion.frames.iter().all(|(t, _)| is_upright(t));
        (turns_slowly(&motion) && !(is_turned && has_glass(self.node))).then_some(motion)
    }
}

fn is_upright(transform: &Affine) -> bool {
    let [across, b, c, down, ..] = transform.as_coeffs();
    across >= 0.0 && down >= 0.0 && b.abs().max(c.abs()) < 1e-4
}

/// What turns is drawn by itself, where its glass would have nothing behind it.
fn has_glass(node: &Node) -> bool {
    let styles = node.primary_styles();
    let parts = [node.before(), node.after()].into_iter().flatten();
    let mut inside = node.children.iter().copied().chain(parts);
    styles.is_some_and(|s| !s.get_effects().backdrop_filter.0.is_empty())
        || inside.any(|id| has_glass(node.with(id)))
}

fn turns_slowly(motion: &Motion) -> bool {
    let sides = |(transform, _): &(Affine, f32)| {
        let [a, b, c, d, ..] = transform.as_coeffs();
        [Vec2::new(a, b), Vec2::new(c, d)]
    };
    motion.frames.array_windows().all(|[one, next]| {
        // Flipping and skewing change one side alone.
        sides(one)
            .into_iter()
            .zip(sides(next))
            .any(|(a, b)| a.dot(b) >= FARTHEST_TURN * a.hypot() * b.hypot())
    })
}

/// Has the animations that began within `began` begin at `at` instead, all in ms.
pub fn begin(doc: &BaseDocument, began: RangeInclusive<f64>, at: f64) {
    let shift = |start: f64| match began.contains(&(start * 1e3)) {
        true => at / 1e3 - start,
        false => 0.0,
    };
    for set in doc.animations().sets.write().values_mut() {
        for transition in &mut set.transitions {
            transition.start_time += shift(transition.start_time - transition.delay);
        }
        for animation in &mut set.animations {
            let (KeyframesIterationState::Finite(done, _)
            | KeyframesIterationState::Infinite(done)) = animation.iteration_state;
            // What has been round before starts anew each time.
            if done == 0.0 {
                animation.started_at += shift(animation.started_at - animation.delay);
            }
        }
    }
}

/// The motions of all elements that have one, and whether anything is animated beside them.
pub fn motions(
    doc: &BaseDocument,
    tracks: &HashMap<NodeId, Vec<Track>>,
) -> (HashMap<NodeId, Motion>, bool) {
    let mut has_others = false;
    let mut sets: HashMap<NodeId, ElementAnimationSet> = tracks
        .keys()
        .map(|id| (*id, ElementAnimationSet::default()))
        .collect();
    for (key, all) in doc.animations().sets.read().iter() {
        let mut set = ElementAnimationSet::default();
        for transition in all.transitions.iter().filter(|t| is_running(&t.state)) {
            if key.pseudo_element.is_none() && is_move(transition.property_animation.property_id())
            {
                set.transitions.push(transition.clone());
            } else {
                has_others = true;
            }
        }
        let running = all.animations.iter().filter(|a| is_running(&a.state));
        set.animations.extend(running.cloned());
        let starts = set.animations.iter().map(|a| a.started_at);
        for map in starts.filter_map(|at| set.get_value_map_for_active_animations(at)) {
            has_others |= !map.keys().all(|property| is_move(property.as_borrowed()));
        }
        if key.pseudo_element.is_some() {
            has_others |= !set.animations.is_empty();
        } else if !set.is_empty() {
            sets.insert(doc.tree().id_from_opaque(key.node), set);
        }
    }
    let scale = doc.viewport().scale();
    let mut motions = HashMap::new();
    for (id, set) in sets {
        let Some(node) = doc.get_node(id) else {
            continue;
        };
        let tracks = tracks.get(&id).map_or(&[][..], |tracks| tracks);
        match (Mover { node, set, tracks }).motion(scale) {
            Some(motion) => drop(motions.insert(id, motion)),
            None => has_others = true,
        }
    }
    (motions, has_others)
}
