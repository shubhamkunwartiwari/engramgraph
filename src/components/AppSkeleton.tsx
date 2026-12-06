/**
 * Loading placeholder that mirrors the real app shell (top bar, sidebar, agent bar, hero and canvas)
 * so nothing jumps when the workspace arrives. The same markup is inlined in index.html so there is
 * a skeleton from the very first paint, before any JavaScript has run: keep the two in sync.
 */
const w = (width: string) => ({ width });

export default function AppSkeleton() {
  return (
    <div className="sk-app" role="status" aria-busy="true" aria-live="polite">
      <span className="sk-status">Loading your workspace…</span>

      <div className="sk-header" aria-hidden="true">
        <div className="sk-row">
          <div className="sk-dot" />
          <div className="sk-bar sk-bar--lg" style={w('120px')} />
        </div>
        <div className="sk-nav">
          {[56, 72, 64, 80].map((n) => (
            <div key={n} className="sk-bar" style={w(`${n}px`)} />
          ))}
        </div>
        <div className="sk-row">
          <div className="sk-pill" style={w('72px')} />
          <div className="sk-pill" style={w('112px')} />
        </div>
      </div>

      <div className="sk-body" aria-hidden="true">
        <aside className="sk-aside">
          <div className="sk-card">
            <div className="sk-bar" style={w('40%')} />
            <div className="sk-tile" style={{ height: '40px' }} />
            {[0, 1, 2, 3, 4, 5].map((i) => (
              <div key={i} className="sk-bar" style={w(`${70 - (i % 3) * 8}%`)} />
            ))}
          </div>
          <div className="sk-card">
            <div className="sk-bar" style={w('50%')} />
            <div className="sk-tile" />
            <div className="sk-tile" />
          </div>
        </aside>

        <main className="sk-main">
          <div className="sk-card" style={{ flexDirection: 'row', alignItems: 'center', flexWrap: 'wrap' }}>
            {[0, 1, 2, 3].map((i) => (
              <div key={i} className="sk-pill" />
            ))}
          </div>
          <div className="sk-card">
            <div className="sk-bar" style={w('22%')} />
            <div className="sk-bar sk-bar--lg" style={w('62%')} />
            <div className="sk-bar" style={w('90%')} />
            <div className="sk-bar" style={w('74%')} />
          </div>
          <div className="sk-card sk-card--canvas" />
        </main>
      </div>
    </div>
  );
}
