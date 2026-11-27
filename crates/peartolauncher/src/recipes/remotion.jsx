import React from 'react';
import {AbsoluteFill, Composition, interpolate, registerRoot, useCurrentFrame} from 'remotion';

function Title() {
  const frame = useCurrentFrame();
  const scale = interpolate(frame, [0, 60], [0.85, 1], {extrapolateRight: 'clamp'});
  return (
    <AbsoluteFill style={{
      alignItems: 'center', justifyContent: 'center',
      background: '#12162a', color: '#e5edff', fontFamily: 'Segoe UI, sans-serif',
    }}>
      <h1 style={{fontSize: 90, transform: `scale(${scale})`}}>Remotion Studio</h1>
    </AbsoluteFill>
  );
}

function Root() {
  return <Composition id="Titolo" component={Title} width={1920} height={1080}
    fps={30} durationInFrames={90} />;
}

registerRoot(Root);
