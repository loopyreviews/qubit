// Every picture in src/assets, by file name. Next copies each one to /_next/static/media/ with a
// content hash in its name, and knows its width and height.
/// <reference types="next/image-types/global" />
import type { StaticImageData } from "next/image";
import blog_k8s_exec_dark from "@/assets/blog-k8s-exec-dark.webp";
import blog_k8s_exec_light from "@/assets/blog-k8s-exec-light.webp";
import blog_k8s_logs_dark from "@/assets/blog-k8s-logs-dark.webp";
import blog_k8s_logs_light from "@/assets/blog-k8s-logs-light.webp";
import blog_k8s_overview_dark from "@/assets/blog-k8s-overview-dark.webp";
import blog_k8s_overview_light from "@/assets/blog-k8s-overview-light.webp";
import blog_k8s_plugins_dark from "@/assets/blog-k8s-plugins-dark.webp";
import blog_k8s_plugins_light from "@/assets/blog-k8s-plugins-light.webp";
import blog_k8s_pods_dark from "@/assets/blog-k8s-pods-dark.webp";
import blog_k8s_pods_light from "@/assets/blog-k8s-pods-light.webp";
import blog_k8s_port_forwards_dark from "@/assets/blog-k8s-port-forwards-dark.webp";
import blog_k8s_port_forwards_light from "@/assets/blog-k8s-port-forwards-light.webp";
import blog_k8s_workload_logs_dark from "@/assets/blog-k8s-workload-logs-dark.webp";
import blog_k8s_workload_logs_light from "@/assets/blog-k8s-workload-logs-light.webp";
import blog_k8s_xray_dark from "@/assets/blog-k8s-xray-dark.webp";
import blog_k8s_xray_light from "@/assets/blog-k8s-xray-light.webp";
import blog_org_audit_dark from "@/assets/blog-org-audit-dark.webp";
import blog_org_audit_light from "@/assets/blog-org-audit-light.webp";
import blog_org_authority_dark from "@/assets/blog-org-authority-dark.webp";
import blog_org_authority_light from "@/assets/blog-org-authority-light.webp";
import blog_org_members_dark from "@/assets/blog-org-members-dark.webp";
import blog_org_members_light from "@/assets/blog-org-members-light.webp";
import blog_org_policies_dark from "@/assets/blog-org-policies-dark.webp";
import blog_org_policies_light from "@/assets/blog-org-policies-light.webp";
import blog_org_vaults_dark from "@/assets/blog-org-vaults-dark.webp";
import blog_org_vaults_light from "@/assets/blog-org-vaults-light.webp";
import blog_ssh_hosts_dark from "@/assets/blog-ssh-hosts-dark.webp";
import blog_ssh_hosts_light from "@/assets/blog-ssh-hosts-light.webp";
import blog_ssh_terminal_dark from "@/assets/blog-ssh-terminal-dark.webp";
import blog_ssh_terminal_light from "@/assets/blog-ssh-terminal-light.webp";
import og_qubit_vs_infisical from "@/assets/og-qubit-vs-infisical.jpg";
import og_qubit_vs_k9s from "@/assets/og-qubit-vs-k9s.jpg";
import og_qubit_vs_lens from "@/assets/og-qubit-vs-lens.jpg";
import og_qubit_vs_teleport from "@/assets/og-qubit-vs-teleport.jpg";
import og_qubit_vs_termius from "@/assets/og-qubit-vs-termius.jpg";
import og from "@/assets/og.jpg";
import shot_hosts_dark from "@/assets/shot-hosts-dark.webp";
import shot_hosts_light from "@/assets/shot-hosts-light.webp";
import shot_inspector_dark from "@/assets/shot-inspector-dark.webp";
import shot_inspector_light from "@/assets/shot-inspector-light.webp";
import shot_members_dark from "@/assets/shot-members-dark.webp";
import shot_members_light from "@/assets/shot-members-light.webp";
import shot_nodes_dark from "@/assets/shot-nodes-dark.webp";
import shot_nodes_light from "@/assets/shot-nodes-light.webp";
import shot_overview_dark from "@/assets/shot-overview-dark.webp";
import shot_overview_light from "@/assets/shot-overview-light.webp";
import shot_palette_dark from "@/assets/shot-palette-dark.webp";
import shot_palette_light from "@/assets/shot-palette-light.webp";
import shot_pods_dark from "@/assets/shot-pods-dark.webp";
import shot_sftp_dark from "@/assets/shot-sftp-dark.webp";
import shot_sftp_light from "@/assets/shot-sftp-light.webp";

const files: Record<string, StaticImageData> = {
  "blog-k8s-exec-dark.webp": blog_k8s_exec_dark,
  "blog-k8s-exec-light.webp": blog_k8s_exec_light,
  "blog-k8s-logs-dark.webp": blog_k8s_logs_dark,
  "blog-k8s-logs-light.webp": blog_k8s_logs_light,
  "blog-k8s-overview-dark.webp": blog_k8s_overview_dark,
  "blog-k8s-overview-light.webp": blog_k8s_overview_light,
  "blog-k8s-plugins-dark.webp": blog_k8s_plugins_dark,
  "blog-k8s-plugins-light.webp": blog_k8s_plugins_light,
  "blog-k8s-pods-dark.webp": blog_k8s_pods_dark,
  "blog-k8s-pods-light.webp": blog_k8s_pods_light,
  "blog-k8s-port-forwards-dark.webp": blog_k8s_port_forwards_dark,
  "blog-k8s-port-forwards-light.webp": blog_k8s_port_forwards_light,
  "blog-k8s-workload-logs-dark.webp": blog_k8s_workload_logs_dark,
  "blog-k8s-workload-logs-light.webp": blog_k8s_workload_logs_light,
  "blog-k8s-xray-dark.webp": blog_k8s_xray_dark,
  "blog-k8s-xray-light.webp": blog_k8s_xray_light,
  "blog-org-audit-dark.webp": blog_org_audit_dark,
  "blog-org-audit-light.webp": blog_org_audit_light,
  "blog-org-authority-dark.webp": blog_org_authority_dark,
  "blog-org-authority-light.webp": blog_org_authority_light,
  "blog-org-members-dark.webp": blog_org_members_dark,
  "blog-org-members-light.webp": blog_org_members_light,
  "blog-org-policies-dark.webp": blog_org_policies_dark,
  "blog-org-policies-light.webp": blog_org_policies_light,
  "blog-org-vaults-dark.webp": blog_org_vaults_dark,
  "blog-org-vaults-light.webp": blog_org_vaults_light,
  "blog-ssh-hosts-dark.webp": blog_ssh_hosts_dark,
  "blog-ssh-hosts-light.webp": blog_ssh_hosts_light,
  "blog-ssh-terminal-dark.webp": blog_ssh_terminal_dark,
  "blog-ssh-terminal-light.webp": blog_ssh_terminal_light,
  "og-qubit-vs-infisical.jpg": og_qubit_vs_infisical,
  "og-qubit-vs-k9s.jpg": og_qubit_vs_k9s,
  "og-qubit-vs-lens.jpg": og_qubit_vs_lens,
  "og-qubit-vs-teleport.jpg": og_qubit_vs_teleport,
  "og-qubit-vs-termius.jpg": og_qubit_vs_termius,
  "og.jpg": og,
  "shot-hosts-dark.webp": shot_hosts_dark,
  "shot-hosts-light.webp": shot_hosts_light,
  "shot-inspector-dark.webp": shot_inspector_dark,
  "shot-inspector-light.webp": shot_inspector_light,
  "shot-members-dark.webp": shot_members_dark,
  "shot-members-light.webp": shot_members_light,
  "shot-nodes-dark.webp": shot_nodes_dark,
  "shot-nodes-light.webp": shot_nodes_light,
  "shot-overview-dark.webp": shot_overview_dark,
  "shot-overview-light.webp": shot_overview_light,
  "shot-palette-dark.webp": shot_palette_dark,
  "shot-palette-light.webp": shot_palette_light,
  "shot-pods-dark.webp": shot_pods_dark,
  "shot-sftp-dark.webp": shot_sftp_dark,
  "shot-sftp-light.webp": shot_sftp_light,
};

export function image(file: string): StaticImageData {
  const found = files[file];
  if (!found) throw new Error(`No picture src/assets/${file}`);
  return found;
}

export const hasImage = (file: string) => file in files;

/** A screenshot drawn for both themes: `<name>-light.webp` and `<name>-dark.webp`. */
export function themed(name: string) {
  return { light: image(`${name}-light.webp`), dark: image(`${name}-dark.webp`) };
}
