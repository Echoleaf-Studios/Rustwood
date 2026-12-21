# Rustwood Licensing Guide

Rustwood is a product of [Echoleaf Studios](https://echoleafstudios.dev).

Rustwood is released under the [Rustwood Source-Available License 1.1](../LICENSE.md). This guide explains the intent in plain language. It is **not legal advice**, and the [license](../LICENSE.md) controls. If you plan to rely on the license commercially or enforce it, have a lawyer review it first.

Version 1.1 allows hosting, rental or resale to third parties only under a separate written agreement that is in place before the activity begins. Without that agreement, the previous restrictions still apply.

## The short version

Rustwood is **source-available, not OSI open source**. The license is deliberately custom because the project wants three things at once:

1. Anyone can use, modify and self-host Rustwood, including a company running its own internal mail.
2. Modifications must be published under the same license once they are put into live use.
3. Hosting, renting, leasing, selling or reselling Rustwood (or a modified version) to third parties requires a separate written agreement with the Licensor made beforehand.

The third rule is the part that ordinary open-source licenses do not provide. The AGPL, for example, lets a hosting company rent out a modified version if it shares the source. Rustwood allows that activity only under a Commercial Agreement.

## What you can do

| Use | Allowed? |
|---|---|
| Run Rustwood for your own personal, family or household mail | Yes |
| Run Rustwood for your company's own staff and domains | Yes |
| Send and receive email with customers, suppliers or other third parties | Yes — that is normal email use |
| Modify Rustwood for your own use | Yes, subject to the publication rule below |
| Share copies at no charge under this license, with source included | Yes |
| Use Rustwood through a hosted service offered by someone else | Only if the provider has a Commercial Agreement in place |
| Run a paid or free hosted mail service for your customers or clients | Only with a Commercial Agreement in place beforehand |
| Sell, rent, lease or sublicense Rustwood or a modified version | Only with a Commercial Agreement in place beforehand |
| Let third parties use a deployment you control, except Authorized Users | Only under a Commercial Agreement |

A company may use Rustwood for itself. It may host for third parties only after a separate written agreement with the Licensor is in place.

## The publication rule

If you modify Rustwood, you must publish the complete source of that modification under the same license within **30 days** of whichever comes first:

- putting the modification into live use for a mail service, including an internal company mail service; or
- distributing the modification.

This applies even when the modification is only used inside your own company. A modification that is never used for live mail and is never distributed does not trigger the rule.

To satisfy the rule, the modified source must be:

- complete enough to build and run the modified version;
- publicly accessible at no charge;
- licensed under the Rustwood Source-Available License 1.1;
- accompanied by the license and a note describing what changed; and
- kept publicly accessible for as long as you use the modification.

A change merged into the upstream Rustwood repository also satisfies the publication rule, because the upstream source is public.

## Commercial Agreements

If you want to offer Rustwood, or a modified version, as a hosted, managed, rented, subscription or resale service, ask the Licensor first. A Commercial Agreement must be in place before the service starts. The agreement can authorize the specific hosting or resale activity and set commercial terms for it.

A donation or support payment does not create a Commercial Agreement and does not grant hosting or resale rights. Without an agreement, the general hosting, sale and rental restrictions apply.

Contact the Licensor through [Echoleaf Studios](https://echoleafstudios.dev) before beginning that activity.

## Why this license exists

Purely permissive licenses do not require changes to be shared and allow commercial hosting. The AGPL requires changes to be shared when the software is distributed or offered over a network, but it still permits a hosting company to offer that service. Source-available licenses such as the Elastic License prohibit certain hosted services but do not require all modifications to be published.

The Rustwood license is intended to combine those protections:

- **Broad use:** no one needs a Rustwood-specific client or account to use the server.
- **Public improvements:** improvements made to the software must come back to the public.
- **Contracted hosting:** a third party cannot take the project and host it for customers without a separate agreement. The project can authorize that use under negotiated terms.

This is a source-available license, not an OSI-approved open-source license. Some companies will not allow their developers to use source-available software. That is a deliberate tradeoff, not an oversight.

## A note for companies

Running Rustwood inside your company is allowed, including for for-profit work. It is also allowed to use Rustwood to send mail to people outside the company and to receive mail from them.

Hosting mailboxes for your customers or clients is different. If someone else is using the server as a service, you are providing a Hosted Service and need a Commercial Agreement with the Licensor in place beforehand. Without that agreement, each organization should operate its own deployment for its own internal use.

## Enforcement and termination

The Licensor may end the license if it is breached, normally with written notice and a 30-day opportunity to fix the problem. An unauthorized hosting, sale or rental activity must stop immediately after notice. If a Commercial Agreement exists, its terms govern the authorized activity and this license continues to govern all other use.

After termination, use, modification, distribution and hosting must stop. Copies already distributed in compliance remain licensed, and modifications already published remain licensed under the same license.

## Questions

This guide is a summary, not a substitute for the license text. Read [LICENSE.md](../LICENSE.md) for the binding terms. If something is unclear, ask the Licensor before building a product or service around Rustwood.
