import type { Metadata } from "next";

export const metadata: Metadata = { title: "Not found · Qubit" };

export default function GlobalNotFound() {
  return (
    <html lang="en">
      <body>
        <h1>Page not found</h1>
        <p>
          <a href="/">Back to Qubit</a>
        </p>
      </body>
    </html>
  );
}
