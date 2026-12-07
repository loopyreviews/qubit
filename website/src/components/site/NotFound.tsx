// The 404 page's body: no header or footer, just the way home.
export default function NotFound() {
  return (
    <main className="notfound wrap">
      <h1>Page not found</h1>
      <p className="muted">This page doesn’t exist.</p>
      <a className="btn btn-mac" href="/">
        Home
      </a>
    </main>
  );
}
