import { ZERO_HANDLE_HEX } from './ent0-table.js';
import {
  DEFAULT_MARKUP_STYLE,
  type AnnotationAttachment,
  type AnnotationDriftDiagnostic,
  type AnnotationItem,
  type AnnotationReplyItem,
  type DriftState,
  type MarkupAnchor,
  type MarkupKind,
  type MarkupStatus,
  type MarkupStyle,
  type ReviewerRole,
} from './types.js';

export function deserializeAnnotationReplyDto(
  raw: unknown,
  fallbackAnnotationId = '',
): AnnotationReplyItem {
  const rep = (raw && typeof raw === 'object' ? raw : {}) as Record<string, unknown>;
  return {
    replyId: String(rep['replyId'] ?? ''),
    annotationId: String(rep['annotationId'] ?? fallbackAnnotationId),
    authorSub: String(rep['authorSub'] ?? ''),
    authorName: String(rep['authorName'] ?? ''),
    authorRole: (typeof rep['authorRole'] === 'string'
      ? rep['authorRole']
      : 'reviewer') as ReviewerRole,
    body: String(rep['body'] ?? ''),
    statusTransition:
      typeof rep['statusTransition'] === 'string'
        ? (rep['statusTransition'] as MarkupStatus)
        : null,
    createdAtMs: Number(rep['createdAtMs'] ?? 0),
  };
}

export function deserializeAnnotationDto(raw: unknown): AnnotationItem {
  const r = (raw && typeof raw === 'object' ? raw : {}) as Record<string, unknown>;
  const existingAnchor =
    r['anchor'] && typeof r['anchor'] === 'object'
      ? (r['anchor'] as Partial<MarkupAnchor>)
      : null;
  const anchorWcsRaw = Array.isArray(r['anchorWcs']) ? (r['anchorWcs'] as number[]) : null;
  const entityBboxRaw = Array.isArray(r['entityBboxWcs'])
    ? (r['entityBboxWcs'] as number[])
    : null;
  const anchor: MarkupAnchor = existingAnchor
    ? {
        mode: existingAnchor.mode === 'entity' ? 'entity' : 'manual_wcs',
        entityHandleHex: existingAnchor.entityHandleHex ?? ZERO_HANDLE_HEX,
        viewportId: Number(existingAnchor.viewportId ?? 0),
        entityGeomHash32: Number(existingAnchor.entityGeomHash32 ?? 0),
        entityBboxWcs: existingAnchor.entityBboxWcs ?? null,
        anchorWcs: existingAnchor.anchorWcs ?? [0, 0],
      }
    : {
        mode: r['anchorMode'] === 'entity' ? 'entity' : 'manual_wcs',
        entityHandleHex:
          typeof r['entityHandleHex'] === 'string' ? r['entityHandleHex'] : ZERO_HANDLE_HEX,
        viewportId: Number(r['viewportId'] ?? 0),
        entityGeomHash32: Number(r['entityGeomHash32'] ?? 0),
        entityBboxWcs:
          entityBboxRaw && entityBboxRaw.length >= 4
            ? [
                Number(entityBboxRaw[0]),
                Number(entityBboxRaw[1]),
                Number(entityBboxRaw[2]),
                Number(entityBboxRaw[3]),
              ]
            : null,
        anchorWcs:
          anchorWcsRaw && anchorWcsRaw.length >= 2
            ? [Number(anchorWcsRaw[0]), Number(anchorWcsRaw[1])]
            : [0, 0],
      };

  const geomObj =
    r['geometry'] && typeof r['geometry'] === 'object'
      ? (r['geometry'] as { params?: unknown })
      : null;
  const params = Array.isArray(geomObj?.params) ? geomObj.params.map(Number) : [];
  const styleRaw =
    r['style'] && typeof r['style'] === 'object' ? (r['style'] as Partial<MarkupStyle>) : {};
  const style: MarkupStyle = { ...DEFAULT_MARKUP_STYLE, ...styleRaw };

  const out: AnnotationItem = {
    annotationId: String(r['annotationId'] ?? ''),
    docId: String(r['docId'] ?? ''),
    createdRevId: String(r['createdRevId'] ?? ''),
    anchoredRevId: String(r['anchoredRevId'] ?? r['createdRevId'] ?? ''),
    layoutName: String(r['layoutName'] ?? 'Model'),
    kind: (typeof r['kind'] === 'string' ? r['kind'] : 'rect') as MarkupKind,
    anchor,
    geometry: { params },
    style,
    contentText: String(r['contentText'] ?? ''),
    status: (typeof r['status'] === 'string' ? r['status'] : 'open') as MarkupStatus,
    severity: (typeof r['severity'] === 'string'
      ? r['severity']
      : 'minor') as AnnotationItem['severity'],
    assignee: String(r['assignee'] ?? ''),
    authorSub: String(r['authorSub'] ?? ''),
    authorName: String(r['authorName'] ?? ''),
    authorRole: (typeof r['authorRole'] === 'string'
      ? r['authorRole']
      : 'reviewer') as ReviewerRole,
    snapshotHashHex: typeof r['snapshotHashHex'] === 'string' ? r['snapshotHashHex'] : null,
    itemRev: Number(r['itemRev'] ?? 1),
    createdAtMs: Number(r['createdAtMs'] ?? 0),
    updatedAtMs: Number(r['updatedAtMs'] ?? 0),
  };

  if (Array.isArray(r['attachments'])) {
    const atts: AnnotationAttachment[] = [];
    for (const rawAtt of r['attachments']) {
      if (!rawAtt || typeof rawAtt !== 'object') continue;
      const a = rawAtt as Record<string, unknown>;
      const entry: AnnotationAttachment = {};
      if (typeof a['snapshotHashHex'] === 'string' && a['snapshotHashHex'].length > 0) {
        entry.snapshotHashHex = a['snapshotHashHex'];
      }
      if (typeof a['imageUrl'] === 'string' && a['imageUrl'].length > 0) {
        entry.imageUrl = a['imageUrl'];
      }
      if (typeof a['caption'] === 'string') {
        entry.caption = a['caption'];
      }
      if (entry.snapshotHashHex || entry.imageUrl) {
        atts.push(entry);
      }
    }
    if (atts.length > 0) {
      out.attachments = atts;
    }
  }

  if (Array.isArray(r['replies'])) {
    out.replies = r['replies'].map((rep) => deserializeAnnotationReplyDto(rep, out.annotationId));
  }

  if (r['drift'] && typeof r['drift'] === 'object') {
    const d = r['drift'] as Record<string, unknown>;
    const deltaRaw = Array.isArray(d['suggestedDeltaWcs'])
      ? (d['suggestedDeltaWcs'] as number[])
      : null;
    const bboxRaw = Array.isArray(d['currentBboxWcs'])
      ? (d['currentBboxWcs'] as number[])
      : null;
    const drift: AnnotationDriftDiagnostic = {
      state: (typeof d['state'] === 'string' ? d['state'] : 'manual_wcs') as DriftState,
      targetRevId: String(d['targetRevId'] ?? ''),
      driftPending: Boolean(d['driftPending']),
    };
    if (deltaRaw && deltaRaw.length >= 2) {
      drift.suggestedDeltaWcs = [Number(deltaRaw[0]), Number(deltaRaw[1])];
    }
    if (bboxRaw && bboxRaw.length >= 4) {
      drift.currentBboxWcs = [
        Number(bboxRaw[0]),
        Number(bboxRaw[1]),
        Number(bboxRaw[2]),
        Number(bboxRaw[3]),
      ];
    }
    if (typeof d['currentGeomHash32'] === 'number') {
      drift.currentGeomHash32 = d['currentGeomHash32'];
    }
    out.drift = drift;
  }

  return out;
}
