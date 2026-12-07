{{- define "qubit.name" -}}
{{- default .Chart.Name .Values.nameOverride | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{- define "qubit.fullname" -}}
{{- if .Values.fullnameOverride -}}
{{- .Values.fullnameOverride | trunc 63 | trimSuffix "-" -}}
{{- else -}}
{{- $name := default .Chart.Name .Values.nameOverride -}}
{{- if contains $name .Release.Name -}}
{{- .Release.Name | trunc 63 | trimSuffix "-" -}}
{{- else -}}
{{- printf "%s-%s" .Release.Name $name | trunc 63 | trimSuffix "-" -}}
{{- end -}}
{{- end -}}
{{- end -}}

{{- define "qubit.labels" -}}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version | replace "+" "_" }}
{{ include "qubit.selectorLabels" . }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
{{- end -}}

{{- define "qubit.selectorLabels" -}}
app.kubernetes.io/name: {{ include "qubit.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}

{{- define "qubit.serviceAccountName" -}}
{{- if .Values.serviceAccount.create -}}
{{- default (include "qubit.fullname" .) .Values.serviceAccount.name -}}
{{- else -}}
{{- default "default" .Values.serviceAccount.name -}}
{{- end -}}
{{- end -}}

{{- define "qubit.secretKeySecret" -}}
{{- default (printf "%s-secret-key" (include "qubit.fullname" .)) .Values.secretKey.existingSecret -}}
{{- end -}}

{{- define "qubit.image" -}}
{{- printf "%s:%s" .Values.image.repository (default .Chart.AppVersion .Values.image.tag) -}}
{{- end -}}

{{/* The optional web app (appWeb): its own name label, so the server's Service never selects it. */}}
{{- define "qubit.appWeb.fullname" -}}
{{- printf "%s-app-web" (include "qubit.fullname" .) | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{- define "qubit.appWeb.selectorLabels" -}}
app.kubernetes.io/name: {{ printf "%s-app-web" (include "qubit.name" .) | trunc 63 | trimSuffix "-" }}
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/component: app-web
{{- end -}}

{{- define "qubit.appWeb.labels" -}}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version | replace "+" "_" }}
{{ include "qubit.appWeb.selectorLabels" . }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
{{- end -}}

{{- define "qubit.appWeb.serviceAccountName" -}}
{{- if .Values.appWeb.serviceAccount.create -}}
{{- default (include "qubit.appWeb.fullname" .) .Values.appWeb.serviceAccount.name -}}
{{- else -}}
{{- default "default" .Values.appWeb.serviceAccount.name -}}
{{- end -}}
{{- end -}}

{{- define "qubit.appWeb.image" -}}
{{- printf "%s:%s" .Values.appWeb.image.repository (default .Chart.AppVersion .Values.appWeb.image.tag) -}}
{{- end -}}
