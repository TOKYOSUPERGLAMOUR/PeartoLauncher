//! Shared row-based scrollbar geometry for the activity and log views.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane { Activities, LogSources, LogOutput }

// Logical positions are always top-based, even for the bottom-following log.
pub fn thumb(height: i32, total: usize, visible: usize, position: usize) -> Option<(i32, i32)> {
    let max = total.saturating_sub(visible);
    if max == 0 || height < 2 { return None; }
    let size = ((height as u64 * visible as u64 / total as u64) as i32).clamp(24.min(height-1), height-1);
    let travel = height-size;
    let top = (travel as u64 * position.min(max) as u64 / max as u64) as i32;
    Some((top,size))
}

pub fn position(pixel: i32, travel: i32, max: usize) -> usize {
    if travel <= 0 { return 0; }
    ((pixel.clamp(0, travel) as u64 * max as u64 + travel as u64/2) / travel as u64) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn hides_when_content_fits() {
        assert_eq!(thumb(400,0,10,0), None);
        assert_eq!(thumb(400,10,10,0), None);
        assert_eq!(thumb(1,100,10,0), None);
    }
    #[test] fn reaches_both_ends_and_scales_to_content() {
        assert_eq!(thumb(400,20,10,0), Some((0,200)));
        assert_eq!(thumb(400,20,10,10), Some((200,200)));
        assert_eq!(thumb(400,10000,10,99999), Some((376,24)));
        assert_eq!(position(-30,200,10),0);
        assert_eq!(position(100,200,10),5);
        assert_eq!(position(300,200,10),10);
    }
}
