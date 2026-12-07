import Link from "next/link";

export default function DocsNotFound() {
  return (
    <main className="docs-main" id="content">
      <div className="doc doc-missing">
        <h1>Page not found</h1>
        <p className="doc-lede">This page isn&rsquo;t in the docs. It may have moved.</p>
        <Link href="/docs" className="btn-solid">
          Docs home
        </Link>
      </div>
    </main>
  );
}
