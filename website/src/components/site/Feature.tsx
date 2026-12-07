// An icon over a short title and a line of copy.
import type { ReactNode } from "react";
import Icon from "./Icon";

interface Props {
  icon: string;
  title: string;
  solid?: boolean;
  id?: string;
  children: ReactNode;
}

export default function Feature({ icon, title, solid = false, id, children }: Props) {
  return (
    <div id={id}>
      <Icon name={icon} kind={solid ? "solid" : "line"} />
      <h3>{title}</h3>
      <p>{children}</p>
    </div>
  );
}
